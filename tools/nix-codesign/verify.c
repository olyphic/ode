/* Build-only verification through Apple's public Security.framework API. */
#include <CoreFoundation/CoreFoundation.h>
#include <Security/Security.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>

int main(int argc, char **argv) {
    if (argc != 2) {
        fputs("usage: ode-verify-signature FILE_OR_BUNDLE\n", stderr);
        return 64;
    }
    struct stat information;
    if (lstat(argv[1], &information) != 0 ||
        (!S_ISREG(information.st_mode) && !S_ISDIR(information.st_mode))) {
        fputs("Signature input must be an ordinary file or bundle directory\n", stderr);
        return 1;
    }
    CFURLRef url = CFURLCreateFromFileSystemRepresentation(
        kCFAllocatorDefault, (const UInt8 *)argv[1], (CFIndex)strlen(argv[1]),
        S_ISDIR(information.st_mode));
    if (url == NULL) {
        fputs("Invalid signature input path\n", stderr);
        return 1;
    }
    SecStaticCodeRef code = NULL;
    OSStatus result = SecStaticCodeCreateWithPath(url, kSecCSDefaultFlags, &code);
    CFRelease(url);
    if (result == errSecSuccess) {
        result = SecStaticCodeCheckValidity(
            code, kSecCSStrictValidate | kSecCSCheckAllArchitectures, NULL);
    }
    if (code != NULL) CFRelease(code);
    if (result != errSecSuccess) {
        fprintf(stderr, "Apple strict signature verification failed (OSStatus %d)\n", (int)result);
        return 1;
    }
    return 0;
}
