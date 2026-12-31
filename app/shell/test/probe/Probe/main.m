// The app's own program is Rust, so `main` here is not Swift either.
#import <Cocoa/Cocoa.h>
extern void probe_start(void);
@interface D : NSObject <NSApplicationDelegate> @end
@implementation D
- (void)applicationDidFinishLaunching:(NSNotification *)n { probe_start(); }
@end
int main(void) {
  @autoreleasepool {
    NSApplication *app = [NSApplication sharedApplication];
    D *d = [D new];
    app.delegate = d;
    [app run];
  }
  return 0;
}
