#import <UIKit/UIKit.h>
#import "LivePad.h"

@interface App : UIResponder <UIApplicationDelegate>
@end
@implementation App
@end

@interface Scene : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@end
@implementation Scene
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session
      options:(UISceneConnectionOptions *)options {
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    UIViewController *controller = [LiveController new];
    self.window.rootViewController = controller;
    [self.window makeKeyAndVisible];
}
@end

// A switch ignores a tap whose press and release UIKit handles in one frame.
// Fingers are never that fast, but a click can be, and so is any tap that
// waited for a busy app. Tell the Mac host once a press has had a whole frame
// to itself. The host holds the release back until then.
@interface StoriesApplication : UIApplication
@end
@implementation StoriesApplication {
    CADisplayLink *_frames;
    NSTimeInterval _press;
    int _seen, _pressed;
}

- (void)sendEvent:(UIEvent *)event {
    [super sendEvent:event];
    for (UITouch *touch in event.allTouches) {
#ifdef WHIT_STORIES_SMOKE
        if (touch.phase == UITouchPhaseBegan) traceStory('T');
        if (touch.phase == UITouchPhaseEnded) traceStory('U');
#endif
        if (touch.phase == UITouchPhaseBegan) [self watch:touch.timestamp];
    }
}

- (void)watch:(NSTimeInterval)press {
    if (!_frames) {
        NSString *path = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/pressed.txt"];
        _pressed = open(path.fileSystemRepresentation, O_WRONLY | O_CREAT | O_TRUNC | O_NOFOLLOW, 0600);
        if (_pressed < 0) abort();
        _frames = [CADisplayLink displayLinkWithTarget:self selector:@selector(frame)];
        [_frames addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
    }
    _press = press;
    _seen = 0;
    _frames.paused = NO;
}

- (void)frame {
    // The first one can follow the press at once.
    if (++_seen < 2) return;
    _frames.paused = YES;
    // The time of the press names it. Its width is fixed, so one write
    // replaces the last one.
    char line[32];
    int n = snprintf(line, sizeof(line), "%020.6f\n", _press * 1e3);
    if (pwrite(_pressed, line, n, 0) != n) abort();
}
@end

int main(int argc, char **argv) {
    @autoreleasepool { return UIApplicationMain(argc, argv, NSStringFromClass(StoriesApplication.class),
                                               NSStringFromClass(App.class)); }
}
