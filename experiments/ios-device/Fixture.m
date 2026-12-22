#import <UIKit/UIKit.h>
#ifdef PROBE_browser
#import "LivePad.h"
#endif

// The only source of motion is a real UIKit touch. Log before rendering so the
// observed pixels and the input receiver can be checked independently.
@interface Pad : UIView
@end

@implementation Pad {
    FILE *_trace;
    UIView *_marker;
    __weak UITouch *_active;
}

- (instancetype)initWithFrame:(CGRect)frame {
    if ((self = [super initWithFrame:frame])) {
        NSString *file = [NSHomeDirectory() stringByAppendingPathComponent:@"Documents/touches.csv"];
        _trace = fopen(file.fileSystemRepresentation, "w");
        if (!_trace) abort();
        self.backgroundColor = UIColor.blackColor;
        _marker = [[UIView alloc] initWithFrame:CGRectMake(0, 0, 30, 30)];
        _marker.userInteractionEnabled = NO;
        _marker.backgroundColor = UIColor.blueColor;
        [self addSubview:_marker];
    }
    return self;
}

- (void)layoutSubviews {
    [super layoutSubviews];
    if ([_marker.backgroundColor isEqual:UIColor.blueColor])
        _marker.center = CGPointMake(CGRectGetMidX(self.bounds), CGRectGetMidY(self.bounds));
}

- (void)record:(UITouch *)touch phase:(char)phase {
    if (phase == 'B' && !_active) _active = touch;
    if (_active != touch) phase = '!';
    CGPoint p = [touch locationInView:self];
    fprintf(_trace, "%c,%.6f,%.6f,%.6f\n", phase, touch.timestamp,
            p.x / self.bounds.size.width, p.y / self.bounds.size.height);
    fflush(_trace);
    _marker.center = p;
    _marker.backgroundColor = phase == 'E' ? UIColor.redColor : UIColor.greenColor;
    if (phase == 'E' || phase == 'C') _active = nil;
}

- (void)touchesBegan:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'B']; }
- (void)touchesMoved:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'M']; }
- (void)touchesEnded:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'E']; }
- (void)touchesCancelled:(NSSet *)s withEvent:(UIEvent *)e { [self record:s.anyObject phase:'C']; }
@end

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
#ifdef PROBE_browser
    UIViewController *controller = [LiveController new];
#else
    UIViewController *controller = [UIViewController new];
    controller.view = [[Pad alloc] initWithFrame:self.window.bounds];
#endif
    self.window.rootViewController = controller;
    [self.window makeKeyAndVisible];
}
@end

int main(int argc, char **argv) {
    @autoreleasepool { return UIApplicationMain(argc, argv, nil, NSStringFromClass(App.class)); }
}
