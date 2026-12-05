#import <AppKit/NSAlert.h>
#import <AppKit/NSApplication.h>
#import <Foundation/Foundation.h>
#import <dispatch/dispatch.h>
#include <stdio.h>
#include <unistd.h>

@interface Launcher : NSObject <NSApplicationDelegate>
@property BOOL receivedURL;
@property(strong) NSTask *server;
@end

@implementation Launcher

- (void)showFailure:(NSString *)details {
    NSAlert *alert = [[NSAlert alloc] init];
    alert.alertStyle = NSAlertStyleCritical;
    alert.messageText = @"ToanWood Local could not start";
    alert.informativeText = details;
    [NSApp activateIgnoringOtherApps:YES];
    [alert runModal];
}

- (void)checkReadiness:(NSTask *)task attempts:(NSUInteger)attempts {
    if (self.server != task || !task.running) return;
    NSURL *url = [NSURL URLWithString:@"http://127.0.0.1:44100/api/v1/hello"];
    NSURLRequest *request = [NSURLRequest requestWithURL:url
                                           cachePolicy:NSURLRequestReloadIgnoringLocalCacheData
                                       timeoutInterval:0.5];
    [[[NSURLSession sharedSession] dataTaskWithRequest:request
                                     completionHandler:^(NSData *data, NSURLResponse *response, NSError *error) {
        NSDictionary *hello = data ? [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL] : nil;
        if ([hello isKindOfClass:[NSDictionary class]] && [hello[@"app"] isEqual:@"toanwood"] &&
            [hello[@"version"] isEqual:@1]) return;
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC), dispatch_get_main_queue(), ^{
            if (self.server != task || !task.running) return;
            if (attempts > 1) {
                [self checkReadiness:task attempts:attempts - 1];
            } else {
                self.server = nil;
                [task terminate];
                [self showFailure:@"The audio server did not answer at http://127.0.0.1:44100/."];
                [NSApp terminate:nil];
            }
        });
    }] resume];
}

- (void)launch:(NSString *)command {
    NSURL *executable = [NSBundle.mainBundle URLForAuxiliaryExecutable:@"toanwood"];
    if (!executable) {
        [self showFailure:@"The application bundle is missing its audio server."];
        [NSApp terminate:nil];
        return;
    }

    NSTask *task = [[NSTask alloc] init];
    task.executableURL = executable;
    task.arguments = @[command];
    // Capture stderr in a private anonymous file so a noisy driver cannot fill a pipe.
    FILE *diagnosticFile = tmpfile();
    NSFileHandle *diagnostics = nil;
    if (diagnosticFile) {
        int fd = dup(fileno(diagnosticFile));
        fclose(diagnosticFile);
        if (fd >= 0) {
            diagnostics = [[NSFileHandle alloc] initWithFileDescriptor:fd closeOnDealloc:YES];
            task.standardError = diagnostics;
        }
    }
    __weak Launcher *launcher = self;
    task.terminationHandler = ^(NSTask *finished) {
        dispatch_async(dispatch_get_main_queue(), ^{
            Launcher *owner = launcher;
            if (!owner) return;
            BOOL owned = owner.server == finished;
            if (owned) owner.server = nil;
            if (finished.terminationReason == NSTaskTerminationReasonExit && finished.terminationStatus != 0) {
                [diagnostics seekToFileOffset:0];
                NSData *data = [diagnostics readDataOfLength:8192];
                NSString *details = data ? [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding] : nil;
                [owner showFailure:details.length ? details : @"The audio server exited during launch."];
            }
            if (owned) [NSApp terminate:nil];
        });
    };
    NSError *error;
    if (![task launchAndReturnError:&error]) {
        [self showFailure:error.localizedDescription];
        if (!self.server.running) [NSApp terminate:nil];
    } else if (!self.server.running) {
        self.server = task;
        [self checkReadiness:task attempts:8];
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
