// One native notification delegate per user GUI session, with private owner connections.
#import <AppKit/AppKit.h>
#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <sys/file.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

enum { FrameLimit = 16384, ClientLimit = 16, PerClientLimit = 128, RecordLimit = 512, WriteLimit = 131072 };
@class Broker;

@interface Client : NSObject
@property(nonatomic) int fd;
@property(nonatomic, weak) Broker *broker;
@property(nonatomic, strong) dispatch_source_t reader;
@property(nonatomic, strong) dispatch_source_t writer;
@property(nonatomic, strong) NSMutableData *input;
@property(nonatomic, strong) NSMutableArray<NSData *> *output;
@property(nonatomic, strong) NSMutableArray<NSNumber *> *priority;
@property(nonatomic) NSUInteger outputBytes;
@property(nonatomic) NSUInteger offset;
@property(nonatomic, copy) NSString *instance;
@property(nonatomic, strong) NSMutableSet<NSString *> *records;
@property(nonatomic, strong) NSMutableSet<NSString *> *permissions;
@property(nonatomic) BOOL permissionRPC;
@end
@implementation Client
@end

@interface Record : NSObject
@property(nonatomic, weak) Client *client;
@property(nonatomic, copy) NSString *token;
@property(nonatomic, copy) NSString *nativeID;
@property(nonatomic, copy) NSDictionary *presentation;
@property(nonatomic) NSTimeInterval expiry;
@end
@implementation Record
@end

@interface Permission : NSObject
@property(nonatomic, weak) Client *client;
@property(nonatomic, copy) NSString *token;
@property(nonatomic, copy) NSString *key;
@property(nonatomic) NSTimeInterval deadline;
@end
@implementation Permission
@end

@interface Broker : NSObject <NSApplicationDelegate, UNUserNotificationCenterDelegate>
@property(nonatomic) int listener;
@property(nonatomic) int lock;
@property(nonatomic, copy) NSString *socketPath;
@property(nonatomic, strong) dispatch_source_t acceptSource;
@property(nonatomic, strong) NSMutableDictionary<NSNumber *, Client *> *clients;
@property(nonatomic, strong) NSMutableDictionary<NSString *, Record *> *records;
@property(nonatomic, strong) UNUserNotificationCenter *center;
@property(nonatomic, strong) NSTimer *expiry;
@property(nonatomic, strong) NSMutableArray<Record *> *authorizationWaiters;
@property(nonatomic, strong) NSMutableDictionary<NSString *, Permission *> *permissions;
@property(nonatomic) BOOL authorizing;
@property(nonatomic) NSUInteger authorizationGeneration;
@property(nonatomic) NSTimeInterval authorizationDeadline;
@property(nonatomic) NSUInteger authorizationRequests;
@property(nonatomic) NSUInteger idleGeneration;
@property(nonatomic) BOOL protocolTest;
@property(nonatomic, copy) NSString *protocolPermissionCode;
@end

static BOOL Token(id value) {
    if (![value isKindOfClass:NSString.class]) return NO;
    const char *text = [value UTF8String];
    size_t count = strlen(text);
    if (count < 1 || count > 128 || count != [value lengthOfBytesUsingEncoding:NSUTF8StringEncoding]) return NO;
    for (size_t index = 0; index < count; index++) {
        unsigned char c = text[index];
        if (!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '-' || c == '_')) return NO;
    }
    return YES;
}

@implementation Broker
- (void)retire:(Record *)record notify:(BOOL)notify {
    if (!record) return;
    if (self.records[record.nativeID] != record) return;
    Client *client = record.client;
    [self.records removeObjectForKey:record.nativeID];
    [client.records removeObject:record.nativeID];
    [self.authorizationWaiters removeObjectIdenticalTo:record];
    [self.center removePendingNotificationRequestsWithIdentifiers:@[record.nativeID]];
    [self.center removeDeliveredNotificationsWithIdentifiers:@[record.nativeID]];
    if (notify && client) [self send:@{@"version":@2, @"op":@"closed", @"id":record.token} to:client priority:NO];
}

- (void)disconnect:(Client *)client {
    if (client.fd < 0) return;
    [self.clients removeObjectForKey:@(client.fd)];
    for (NSString *key in [client.records copy]) [self retire:self.records[key] notify:NO];
    for (NSString *key in [client.permissions copy]) [self.permissions removeObjectForKey:key];
    [client.permissions removeAllObjects];
    if (client.reader) { dispatch_source_cancel(client.reader); client.reader = nil; }
    if (client.writer) { dispatch_source_cancel(client.writer); client.writer = nil; }
    close(client.fd);
    client.fd = -1;
    [client.output removeAllObjects];
    [client.priority removeAllObjects];
    client.outputBytes = 0;
    if (self.clients.count == 0) [self idle];
}

- (void)flush:(Client *)client {
    while (client.fd >= 0 && client.output.count) {
        NSData *frame = client.output[0];
        ssize_t count = send(client.fd, (const char *)frame.bytes + client.offset, frame.length - client.offset, 0);
        if (count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) return;
        if (count < 0 && errno == EINTR) continue;
        if (count <= 0) { [self disconnect:client]; return; }
        client.offset += (NSUInteger)count;
        client.outputBytes -= (NSUInteger)count;
        if (client.offset == frame.length) {
            [client.output removeObjectAtIndex:0];
            [client.priority removeObjectAtIndex:0];
            client.offset = 0;
        }
    }
    if (client.writer && client.output.count == 0) { dispatch_source_cancel(client.writer); client.writer = nil; }
}

- (void)send:(NSDictionary *)message to:(Client *)client priority:(BOOL)priority {
    if (!client || client.fd < 0) return;
    NSData *payload = [NSJSONSerialization dataWithJSONObject:message options:0 error:NULL];
    if (!payload || payload.length > FrameLimit) { [self disconnect:client]; return; }
    uint32_t length = htonl((uint32_t)payload.length);
    NSMutableData *frame = [NSMutableData dataWithBytes:&length length:4];
    [frame appendData:payload];
    // Never let routine acknowledgement/closure traffic displace a click. Keep
    // a partially written first frame intact so framing remains valid.
    if (priority) {
        for (NSInteger index = (NSInteger)client.output.count - 1; index >= 0 && client.outputBytes + frame.length > WriteLimit; index--) {
            if ((index == 0 && client.offset) || client.priority[(NSUInteger)index].boolValue) continue;
            client.outputBytes -= client.output[(NSUInteger)index].length;
            [client.output removeObjectAtIndex:(NSUInteger)index];
            [client.priority removeObjectAtIndex:(NSUInteger)index];
        }
    }
    if (client.outputBytes + frame.length > WriteLimit) { [self disconnect:client]; return; }
    [client.output addObject:frame];
    [client.priority addObject:@(priority)];
    client.outputBytes += frame.length;
    [self flush:client];
    if (client.fd >= 0 && client.output.count && !client.writer) {
        __weak Broker *weakSelf = self;
        __weak Client *weakClient = client;
        client.writer = dispatch_source_create(DISPATCH_SOURCE_TYPE_WRITE, (uintptr_t)client.fd, 0, dispatch_get_main_queue());
        dispatch_source_set_event_handler(client.writer, ^{ [weakSelf flush:weakClient]; });
        dispatch_resume(client.writer);
    }
}

- (void)fail:(Record *)record code:(NSString *)code {
    if (self.records[record.nativeID] != record) return;
    [self send:@{@"version":@2, @"op":@"failed", @"id":record.token, @"code":code} to:record.client priority:NO];
    [self retire:record notify:NO];
}

- (void)submit:(Record *)record {
    if (self.records[record.nativeID] != record || !record.client || record.expiry <= NSDate.date.timeIntervalSince1970) return;
    if (self.protocolTest) { [self send:@{@"version":@2, @"op":@"delivered", @"id":record.token} to:record.client priority:NO]; return; }
    UNMutableNotificationContent *content = [UNMutableNotificationContent new];
    content.title = record.presentation[@"summary"];
    content.body = record.presentation[@"body"] ?: @"";
    content.categoryIdentifier = @"ode-message";
    NSString *sound = record.presentation[@"sound"];
    if (sound.length) content.sound = [sound isEqualToString:@"NSUserNotificationDefaultSoundName"] ? UNNotificationSound.defaultSound : [UNNotificationSound soundNamed:sound];
    UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:record.nativeID content:content trigger:nil];
    __weak Broker *weakSelf = self;
    [self.center addNotificationRequest:request withCompletionHandler:^(NSError *error) {
        dispatch_async(dispatch_get_main_queue(), ^{
            Broker *broker = weakSelf;
            if (broker.records[record.nativeID] != record) {
                [broker.center removeDeliveredNotificationsWithIdentifiers:@[record.nativeID]];
                [broker.center removePendingNotificationRequestsWithIdentifiers:@[record.nativeID]];
                return;
            }
            if (error) [broker fail:record code:@"delivery_failed"];
            else [broker send:@{@"version":@2, @"op":@"delivered", @"id":record.token} to:record.client priority:NO];
        });
    }];
}

- (BOOL)ensureCenter {
    if (self.center || self.protocolTest) return YES;
    @try { self.center = UNUserNotificationCenter.currentNotificationCenter; self.center.delegate = self; }
    @catch (NSException *exception) { (void)exception; return NO; }
    UNNotificationAction *open = [UNNotificationAction actionWithIdentifier:@"open-message" title:@"Open message" options:UNNotificationActionOptionNone];
    UNNotificationCategory *category = [UNNotificationCategory categoryWithIdentifier:@"ode-message" actions:@[open] intentIdentifiers:@[] options:UNNotificationCategoryOptionCustomDismissAction];
    [self.center setNotificationCategories:[NSSet setWithObject:category]];
    return YES;
}

- (void)answerPermission:(Permission *)permission code:(NSString *)code {
    if (!permission || self.permissions[permission.key] != permission) return;
    Client *client = permission.client;
    [self.permissions removeObjectForKey:permission.key];
    [client.permissions removeObject:permission.key];
    [self send:@{@"version":@2, @"op":@"permission", @"request":permission.token, @"code":code} to:client priority:NO];
}

- (void)finishAuthorization:(BOOL)granted code:(NSString *)code generation:(NSUInteger)generation {
    if (!self.authorizing || self.authorizationGeneration != generation) return;
    self.authorizing = NO;
    self.authorizationGeneration++;
    if (self.protocolTest) self.protocolPermissionCode = granted ? @"granted" : ([code isEqualToString:@"denied"] ? @"denied" : nil);
    NSArray<Record *> *waiting = [self.authorizationWaiters copy];
    [self.authorizationWaiters removeAllObjects];
    for (Record *pending in waiting) {
        if (granted) [self submit:pending];
        else [self fail:pending code:code];
    }
    for (Permission *permission in [self.permissions.allValues copy]) [self answerPermission:permission code:granted ? @"granted" : code];
}

- (void)beginAuthorization {
    if (self.authorizing) return;
    self.authorizing = YES;
    NSUInteger generation = ++self.authorizationGeneration;
    self.authorizationDeadline = NSDate.date.timeIntervalSince1970 + 90;
    self.authorizationRequests++;
    __weak Broker *weakSelf = self;
    if (!self.protocolTest) {
        [self.center requestAuthorizationWithOptions:(UNAuthorizationOptionAlert | UNAuthorizationOptionSound) completionHandler:^(BOOL granted, NSError *error) {
            dispatch_async(dispatch_get_main_queue(), ^{ [weakSelf finishAuthorization:granted && !error code:error ? @"authorization_failed" : @"denied" generation:generation]; });
        }];
    }
}

- (void)authorize:(Record *)record {
    __weak Broker *weakSelf = self;
    NSUInteger observedGeneration = self.authorizationGeneration;
    [self.center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
        dispatch_async(dispatch_get_main_queue(), ^{
            Broker *broker = weakSelf;
            if (broker.records[record.nativeID] != record) return;
            // A settings reply begun before another owner's prompt settled must
            // not initiate a duplicate authorization request from stale state.
            if (broker.authorizationGeneration != observedGeneration) { [broker authorize:record]; return; }
            if (settings.authorizationStatus == UNAuthorizationStatusAuthorized || settings.authorizationStatus == UNAuthorizationStatusProvisional) { [broker submit:record]; return; }
            if (settings.authorizationStatus != UNAuthorizationStatusNotDetermined) { [broker fail:record code:@"denied"]; return; }
            if (![broker.authorizationWaiters containsObject:record]) [broker.authorizationWaiters addObject:record];
            [broker beginAuthorization];
        });
    }];
}

- (void)checkPermission:(Permission *)permission {
    if (self.protocolTest) {
        if (self.protocolPermissionCode) [self answerPermission:permission code:self.protocolPermissionCode];
        else [self beginAuthorization];
        return;
    }
    __weak Broker *weakSelf = self;
    NSUInteger observedGeneration = self.authorizationGeneration;
    [self.center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
        dispatch_async(dispatch_get_main_queue(), ^{
            Broker *broker = weakSelf;
            if (broker.permissions[permission.key] != permission) return;
            if (broker.authorizationGeneration != observedGeneration) { [broker checkPermission:permission]; return; }
            if (settings.authorizationStatus == UNAuthorizationStatusAuthorized || settings.authorizationStatus == UNAuthorizationStatusProvisional) [broker answerPermission:permission code:@"granted"];
            else if (settings.authorizationStatus != UNAuthorizationStatusNotDetermined) [broker answerPermission:permission code:@"denied"];
            else [broker beginAuthorization];
        });
    }];
}

- (void)message:(NSDictionary *)message client:(Client *)client {
    if (![message[@"version"] isEqual:@2] || ![message[@"op"] isKindOfClass:NSString.class]) { [self disconnect:client]; return; }
    NSString *op = message[@"op"];
    if (!client.instance) {
        if (![op isEqualToString:@"hello"] || !Token(message[@"instance"])) { [self disconnect:client]; return; }
        for (Client *other in self.clients.allValues) if ([other.instance isEqual:message[@"instance"]]) { [self disconnect:client]; return; }
        client.instance = message[@"instance"];
        client.permissionRPC = [message[@"permission_rpc"] isEqual:@YES];
        [self send:client.permissionRPC ? @{@"version":@2, @"op":@"ready", @"permission_rpc":@YES} : @{@"version":@2, @"op":@"ready"} to:client priority:NO];
        return;
    }
    if ([op isEqualToString:@"disconnect"]) { [self disconnect:client]; return; }
    if ([op isEqualToString:@"permission"] || [op isEqualToString:@"permission_cancel"]) {
        NSString *request = message[@"request"];
        if (!client.permissionRPC || !Token(request) || [message count] != 3) { [self disconnect:client]; return; }
        NSString *key = [NSString stringWithFormat:@"%@.%@", client.instance, request];
        if ([op isEqualToString:@"permission_cancel"]) {
            [self.permissions removeObjectForKey:key];
            [client.permissions removeObject:key];
            return;
        }
        if (self.permissions[key]) return;
        if (client.permissions.count >= 16) {
            [self send:@{@"version":@2, @"op":@"permission", @"request":request, @"code":@"capacity"} to:client priority:NO];
            return;
        }
        Permission *permission = [Permission new];
        permission.client = client; permission.token = request; permission.key = key; permission.deadline = NSDate.date.timeIntervalSince1970 + 95;
        self.permissions[key] = permission;
        [client.permissions addObject:key];
        if (![self ensureCenter]) { [self answerPermission:permission code:@"initialization_failed"]; return; }
        [self checkPermission:permission];
        return;
    }
    if (self.protocolTest && [op isEqualToString:@"test-permission-state"]) {
        [self send:@{@"version":@2, @"op":@"test-permission-state", @"code":[NSString stringWithFormat:@"%lu", (unsigned long)self.authorizationRequests]} to:client priority:NO];
        return;
    }
    if (self.protocolTest && [op isEqualToString:@"test-permission-status"]) {
        NSString *code = message[@"code"];
        if (![@[@"granted", @"denied", @"not_determined"] containsObject:code] || self.authorizing) { [self disconnect:client]; return; }
        self.protocolPermissionCode = [code isEqualToString:@"not_determined"] ? nil : code;
        return;
    }
    if (self.protocolTest && [op isEqualToString:@"test-record-count"]) {
        [self send:@{@"version":@2, @"op":@"test-record-count", @"code":[NSString stringWithFormat:@"%lu", (unsigned long)self.records.count]} to:client priority:NO];
        return;
    }
    if (self.protocolTest && [op isEqualToString:@"test-permission-result"]) {
        NSString *code = message[@"code"];
        if (![@[@"granted", @"denied", @"authorization_failed"] containsObject:code]) { [self disconnect:client]; return; }
        [self finishAuthorization:[code isEqualToString:@"granted"] code:code generation:self.authorizationGeneration];
        return;
    }
    NSString *token = message[@"id"];
    if (!Token(token)) { [self disconnect:client]; return; }
    NSString *nativeID = [NSString stringWithFormat:@"%@.%@", client.instance, token];
    if ([op isEqualToString:@"close"]) { [self retire:self.records[nativeID] notify:NO]; return; }
    if (self.protocolTest && [op isEqualToString:@"test-activate"]) {
        Record *record = self.records[nativeID];
        if (record) {
            [self send:@{@"version":@2, @"op":@"activated", @"id":record.token} to:record.client priority:YES];
            [self retire:record notify:NO];
        }
        return;
    }
    if (![op isEqualToString:@"show"] || self.records[nativeID]) { [self disconnect:client]; return; }
    if (![message[@"summary"] isKindOfClass:NSString.class] ||
        [message[@"summary"] lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > FrameLimit ||
        (message[@"body"] && ![message[@"body"] isKindOfClass:NSString.class]) ||
        (message[@"sound"] && (![message[@"sound"] isKindOfClass:NSString.class] || [message[@"sound"] lengthOfBytesUsingEncoding:NSUTF8StringEncoding] > 128)) ||
        ![message[@"expires_at"] isKindOfClass:NSNumber.class]) { [self disconnect:client]; return; }
    NSTimeInterval now = NSDate.date.timeIntervalSince1970;
    NSTimeInterval expiry = [message[@"expires_at"] doubleValue];
    if (!isfinite(expiry) || expiry <= now || expiry > now + 86401 || client.records.count >= PerClientLimit || self.records.count >= RecordLimit) {
        [self send:@{@"version":@2, @"op":@"failed", @"id":token, @"code":@"capacity_or_expiry"} to:client priority:NO];
        return;
    }
    if (![self ensureCenter]) { [self send:@{@"version":@2, @"op":@"failed", @"id":token, @"code":@"initialization_failed"} to:client priority:NO]; return; }
    Record *record = [Record new];
    record.client = client; record.token = token; record.nativeID = nativeID; record.presentation = message; record.expiry = expiry;
    self.records[nativeID] = record;
    [client.records addObject:nativeID];
    if (self.protocolTest && [message[@"test_wait_permission"] isEqual:@YES]) {
        if ([self.protocolPermissionCode isEqualToString:@"granted"]) [self submit:record];
        else if ([self.protocolPermissionCode isEqualToString:@"denied"]) [self fail:record code:@"denied"];
        else { [self.authorizationWaiters addObject:record]; [self beginAuthorization]; }
    }
    else if (self.protocolTest) [self submit:record];
    else [self authorize:record];
}

- (void)read:(Client *)client {
    if (!client || client.fd < 0) return;
    unsigned char buffer[4096];
    for (int turn = 0; turn < 16; turn++) {
        ssize_t count = recv(client.fd, buffer, sizeof(buffer), 0);
        if (count < 0 && errno == EINTR) continue;
        if (count < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) break;
        if (count <= 0) { [self disconnect:client]; return; }
        [client.input appendBytes:buffer length:(NSUInteger)count];
        while (client.input.length >= 4) {
            uint32_t length;
            memcpy(&length, client.input.bytes, 4);
            length = ntohl(length);
            if (length == 0 || length > FrameLimit) { [self disconnect:client]; return; }
            if (client.input.length < (NSUInteger)length + 4) break;
            NSData *payload = [client.input subdataWithRange:NSMakeRange(4, length)];
            [client.input replaceBytesInRange:NSMakeRange(0, (NSUInteger)length + 4) withBytes:NULL length:0];
            id message = [NSJSONSerialization JSONObjectWithData:payload options:0 error:NULL];
            if (![message isKindOfClass:NSDictionary.class]) { [self disconnect:client]; return; }
            [self message:message client:client];
            if (client.fd < 0) return;
        }
    }
}

- (void)acceptClients {
    for (int turn = 0; turn < ClientLimit; turn++) {
        int fd = accept(self.listener, NULL, NULL);
        if (fd < 0) return;
        uid_t uid; gid_t gid;
        if (getpeereid(fd, &uid, &gid) != 0 || uid != geteuid() || self.clients.count >= ClientLimit || fcntl(fd, F_SETFL, O_NONBLOCK) != 0) { close(fd); continue; }
        int yes = 1;
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &yes, sizeof(yes));
        fcntl(fd, F_SETFD, FD_CLOEXEC);
        Client *client = [Client new];
        client.fd = fd; client.broker = self; client.input = [NSMutableData data]; client.output = [NSMutableArray array]; client.priority = [NSMutableArray array]; client.records = [NSMutableSet set]; client.permissions = [NSMutableSet set];
        self.clients[@(fd)] = client;
        self.idleGeneration++;
        __weak Broker *weakSelf = self;
        __weak Client *weakClient = client;
        client.reader = dispatch_source_create(DISPATCH_SOURCE_TYPE_READ, (uintptr_t)fd, 0, dispatch_get_main_queue());
        dispatch_source_set_event_handler(client.reader, ^{ [weakSelf read:weakClient]; });
        dispatch_resume(client.reader);
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{ if (weakClient && !weakClient.instance) [weakSelf disconnect:weakClient]; });
    }
}

- (void)idle {
    NSUInteger generation = ++self.idleGeneration;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        if (self.idleGeneration == generation && self.clients.count == 0) [NSApp terminate:nil];
    });
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    (void)notification;
    __weak Broker *weakSelf = self;
    self.acceptSource = dispatch_source_create(DISPATCH_SOURCE_TYPE_READ, (uintptr_t)self.listener, 0, dispatch_get_main_queue());
    dispatch_source_set_event_handler(self.acceptSource, ^{ [weakSelf acceptClients]; });
    dispatch_resume(self.acceptSource);
    self.expiry = [NSTimer scheduledTimerWithTimeInterval:1 repeats:YES block:^(NSTimer *timer) {
        (void)timer;
        Broker *broker = weakSelf;
        NSTimeInterval now = NSDate.date.timeIntervalSince1970;
        if (broker.authorizing && broker.authorizationDeadline <= now) [broker finishAuthorization:NO code:@"authorization_timeout" generation:broker.authorizationGeneration];
        for (Permission *permission in [broker.permissions.allValues copy]) if (permission.deadline <= now) [broker answerPermission:permission code:@"authorization_timeout"];
        for (Record *record in [broker.records.allValues copy]) if (record.expiry <= now) [broker retire:record notify:YES];
    }];
    [self idle];
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center willPresentNotification:(UNNotification *)notification withCompletionHandler:(void (^)(UNNotificationPresentationOptions))completionHandler {
    (void)center; (void)notification;
    completionHandler(UNNotificationPresentationOptionBanner | UNNotificationPresentationOptionList | UNNotificationPresentationOptionSound);
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center didReceiveNotificationResponse:(UNNotificationResponse *)response withCompletionHandler:(void (^)(void))completionHandler {
    (void)center;
    dispatch_async(dispatch_get_main_queue(), ^{
        Record *record = self.records[response.notification.request.identifier];
        if (record) {
            BOOL activated = [response.actionIdentifier isEqualToString:UNNotificationDefaultActionIdentifier] || [response.actionIdentifier isEqualToString:@"open-message"];
            if (activated) [self send:@{@"version":@2, @"op":@"activated", @"id":record.token} to:record.client priority:YES];
            [self retire:record notify:!activated];
        }
        completionHandler();
    });
}

- (void)applicationWillTerminate:(NSNotification *)notification {
    (void)notification;
    [self.expiry invalidate];
    for (Client *client in [self.clients.allValues copy]) [self disconnect:client];
    if (self.acceptSource) dispatch_source_cancel(self.acceptSource);
    close(self.listener);
    unlink(self.socketPath.fileSystemRepresentation);
    // Keep the startup lock until the listening endpoint has been removed.
    flock(self.lock, LOCK_UN);
    close(self.lock);
}
@end

int OdeRunBroker(const char *socketPath, BOOL protocolTest) {
    struct stat directory;
    NSString *path = [NSString stringWithUTF8String:socketPath];
    const char *parent = path.stringByDeletingLastPathComponent.fileSystemRepresentation;
    if (lstat(parent, &directory) != 0 || !S_ISDIR(directory.st_mode) || directory.st_uid != geteuid() || (directory.st_mode & 077) != 0) return 2;
    if (strlen(socketPath) >= sizeof(((struct sockaddr_un *)0)->sun_path)) return 2;
    NSString *lockPath = [path stringByAppendingString:@".lock"];
    int lock = open(lockPath.fileSystemRepresentation, O_CREAT | O_RDWR | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (lock < 0) return 2;
    struct stat lockInfo;
    if (fstat(lock, &lockInfo) != 0 || !S_ISREG(lockInfo.st_mode) || lockInfo.st_uid != geteuid() || (lockInfo.st_mode & 077) != 0) { close(lock); return 2; }
    if (flock(lock, LOCK_EX | LOCK_NB) != 0) { close(lock); return 0; }
    struct stat existing;
    if (lstat(socketPath, &existing) == 0) {
        if (!S_ISSOCK(existing.st_mode) || existing.st_uid != geteuid()) { close(lock); return 2; }
        unlink(socketPath);
    } else if (errno != ENOENT) { close(lock); return 2; }
    int listener = socket(AF_UNIX, SOCK_STREAM, 0);
    if (listener < 0) { close(lock); return 2; }
    struct sockaddr_un address;
    memset(&address, 0, sizeof(address)); address.sun_family = AF_UNIX; address.sun_len = sizeof(address);
    strlcpy(address.sun_path, socketPath, sizeof(address.sun_path));
    mode_t old = umask(077);
    int bound = bind(listener, (const struct sockaddr *)&address, sizeof(address));
    umask(old);
    if (bound != 0 || listen(listener, ClientLimit) != 0 || fcntl(listener, F_SETFL, O_NONBLOCK) != 0) { close(listener); close(lock); return 2; }
    fcntl(listener, F_SETFD, FD_CLOEXEC);
    NSApplication *app = NSApplication.sharedApplication;
    [app setActivationPolicy:NSApplicationActivationPolicyAccessory];
    __attribute__((objc_precise_lifetime)) Broker *broker = [Broker new];
    broker.listener = listener; broker.lock = lock; broker.socketPath = path;
    broker.protocolTest = protocolTest;
    broker.clients = [NSMutableDictionary dictionary]; broker.records = [NSMutableDictionary dictionary]; broker.authorizationWaiters = [NSMutableArray array]; broker.permissions = [NSMutableDictionary dictionary];
    app.delegate = broker;
    [app run];
    return 0;
}
