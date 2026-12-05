#import <AppKit/NSApplication.h>
#import <Foundation/NSBundle.h>
#import <Foundation/NSTask.h>
#import <Foundation/NSURL.h>
#import <dispatch/dispatch.h>

@interface Launcher : NSObject <NSApplicationDelegate>
@property BOOL receivedURL;
@property(strong) NSTask *server;
@end

@implementation Launcher

- (void)launch:(NSString *)command {
    NSURL *executable = [NSBundle.mainBundle URLForAuxiliaryExecutable:@"toanwood"];
    if (!executable) return;

    NSTask *task = [[NSTask alloc] init];
    task.executableURL = executable;
    task.arguments = @[command];
    NSError *error;
    if (![task launchAndReturnError:&error]) {
        [NSApp presentError:error];
    } else if (!self.server.running) {
        self.server = task;
    }
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!self.receivedURL) [self launch:@"open"];
    });
}

- (void)application:(NSApplication *)application openURLs:(NSArray<NSURL *> *)urls {
    self.receivedURL = YES;
    for (NSURL *url in urls) {
        if ([url.absoluteString isEqualToString:@"toanwood://start"]) {
            [self launch:@"toanwood://start"];
            break;
        }
    }
}

- (BOOL)applicationShouldHandleReopen:(NSApplication *)application hasVisibleWindows:(BOOL)visible {
    [self launch:@"open"];
    return NO;
}

- (void)applicationWillTerminate:(NSNotification *)notification {
    if (self.server.running) [self.server terminate];
}
@end

int main(void) {
    @autoreleasepool {
        NSApplication *application = NSApplication.sharedApplication;
        __attribute__((objc_precise_lifetime)) Launcher *delegate = [[Launcher alloc] init];
        application.delegate = delegate;
        [application run];
    }
    return 0;
}
