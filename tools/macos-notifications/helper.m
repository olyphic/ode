// Own-identity native broker bootstrap. Content travels only over private owner sockets.
#import <Foundation/Foundation.h>
#import <CoreServices/CoreServices.h>
#include <string.h>

extern int OdeRunBroker(const char *socketPath, BOOL protocolTest);

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        BOOL broker = argc == 3 && strcmp(argv[1], "--broker") == 0;
        BOOL protocolTest = argc == 3 && strcmp(argv[1], "--broker-protocol-test") == 0;
        // A cold notification launch cannot resume a live owner and never creates
        // a session, requests authorization, or sends another notification.
        if (!broker && !protocolTest) return 0;
        if (protocolTest) return OdeRunBroker(argv[2], YES);
        // Runtime materialization does not open the bundle through Launch Services.
        // Register this actual own-identity bundle before notification initialization.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        OSStatus status = LSRegisterURL((__bridge CFURLRef)NSBundle.mainBundle.bundleURL, true);
#pragma clang diagnostic pop
        return status == noErr ? OdeRunBroker(argv[2], NO) : 2;
    }
}
