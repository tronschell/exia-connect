#import <AppKit/AppKit.h>
#import <QuartzCore/CAMetalLayer.h>
#import <ServiceManagement/ServiceManagement.h>
#import <UserNotifications/UserNotifications.h>
#include <errno.h>
#include <malloc/malloc.h>
#include <signal.h>
#include <unistd.h>

extern void connect_tray_request(int kind);

@interface ExiaStatus : NSObject
@property(strong) NSStatusItem *item;
@property BOOL busy;
@property BOOL offerUpdate;
@end
static ExiaStatus *status;
@implementation ExiaStatus
- (void)open:(id)sender { connect_tray_request(1); }
- (void)updateEvery:(id)sender { connect_tray_request(3); }
- (void)quit:(id)sender {
    if (!self.busy) [NSApp terminate:nil];
}
- (NSMenu *)newMenu {
    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"Exia Connect"];
    menu.autoenablesItems = NO;
    if (self.offerUpdate && !self.busy)
        [menu addItemWithTitle:@"Update All" action:@selector(updateEvery:) keyEquivalent:@""].target = self;
    [menu addItemWithTitle:@"Open Exia Connect" action:@selector(open:) keyEquivalent:@""].target = self;
    NSMenuItem *quit = [menu addItemWithTitle:@"Quit Exia Connect" action:@selector(quit:) keyEquivalent:@"q"];
    quit.target = self;
    quit.enabled = !self.busy;
    return menu;
}
- (void)press:(NSStatusBarButton *)button {
    NSEvent *event = NSApp.currentEvent;
    if (event.type == NSEventTypeRightMouseDown || (event.modifierFlags & NSEventModifierFlagControl)) {
        self.item.menu = [self newMenu];
        [button performClick:nil];
        self.item.menu = nil;
    } else {
        connect_tray_request(4);
    }
}
@end

int connect_tray_start(void) {
    status = [ExiaStatus new];
    status.item = [NSStatusBar.systemStatusBar statusItemWithLength:NSSquareStatusItemLength];
    NSStatusBarButton *button = status.item.button;
    if (!button) return 0;
    NSImage *icon = NSApp.applicationIconImage.copy;
    icon.size = NSMakeSize(20,20);
    button.image = icon;
    button.toolTip = @"Exia Connect";
    [button setAccessibilityLabel:@"Exia Connect"];
    button.target = status;
    button.action = @selector(press:);
    [button sendActionOn:NSEventMaskLeftMouseDown | NSEventMaskRightMouseDown];
    return 1;
}
void connect_tray_stop(void) {}
static NSWindow *panel;
void connect_tray_closed(void) { panel = nil; }
void connect_tray_busy(int busy) { status.busy = busy != 0; }
void connect_tray_update_all(int offer) { status.offerUpdate = offer != 0; }

static const CGFloat panel_radius = 30, panel_gap = 8;
void connect_window_front(void *view) {
    NSWindow *window = [(__bridge NSView *)view window];
    if (!window) return;
    [window makeKeyAndOrderFront:nil];
}
void connect_panel_glass(void *handle, int hangs) {
    NSView *view = (__bridge NSView *)handle;
    NSWindow *window = view.window;
    NSView *content = window.contentView;
    if (hangs) panel = window;
    window.styleMask = NSWindowStyleMaskBorderless | (hangs ? NSWindowStyleMaskNonactivatingPanel : 0);
    window.movableByWindowBackground = !hangs;
    window.appearance = [NSAppearance appearanceNamed:NSAppearanceNameDarkAqua];
    window.backgroundColor = NSColor.clearColor;
    window.opaque = NO;
    window.hasShadow = YES;
    CALayer *layer = view.layer;
    if ([layer isKindOfClass:CAMetalLayer.class]) ((CAMetalLayer *)layer).maximumDrawableCount = 2;
    Class liquid = NSClassFromString(@"NSGlassEffectView");
    NSView *glass = nil;
    if (liquid) {
        glass = [[liquid alloc] initWithFrame:content.bounds];
        [glass setValue:@(panel_radius) forKey:@"cornerRadius"];
    } else {
        NSVisualEffectView *pane = [[NSVisualEffectView alloc] initWithFrame:content.bounds];
        pane.material = NSVisualEffectMaterialHUDWindow;
        pane.blendingMode = NSVisualEffectBlendingModeBehindWindow;
        pane.state = NSVisualEffectStateActive;
        CGFloat side = 2 * panel_radius + 1;
        NSImage *mask = [NSImage imageWithSize:NSMakeSize(side, side) flipped:NO drawingHandler:^BOOL(NSRect r) {
            [NSColor.blackColor set];
            [[NSBezierPath bezierPathWithRoundedRect:r xRadius:panel_radius yRadius:panel_radius] fill];
            return YES;
        }];
        mask.capInsets = NSEdgeInsetsMake(panel_radius, panel_radius, panel_radius, panel_radius);
        mask.resizingMode = NSImageResizingModeStretch;
        pane.maskImage = mask;
        glass = pane;
    }
    NSView *shape = [[NSView alloc] initWithFrame:content.bounds];
    shape.wantsLayer = YES;
    shape.layer.cornerRadius = panel_radius;
    shape.layer.masksToBounds = YES;
    glass.autoresizingMask = shape.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    [shape addSubview:glass];
    [content addSubview:shape positioned:NSWindowBelow relativeTo:view];
    [window makeFirstResponder:view];
}
void connect_panel_place(void *handle, double width, double full, int first) {
    NSView *view = (__bridge NSView *)handle;
    NSWindow *window = view.window;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!window) return;
        if (window != panel) {
            NSRect old = window.frame;
            [window setFrame:NSMakeRect(NSMinX(old), NSMaxY(old) - full, width, full) display:YES];
            if (first) [window center];
            return;
        }
        NSStatusBarButton *button = status.item.button;
        NSWindow *bar = button.window;
        BOOL shown = bar && (bar.occlusionState & NSWindowOcclusionStateVisible) && bar.screen;
        NSScreen *screen = shown ? bar.screen : (NSScreen.mainScreen ?: NSScreen.screens.firstObject);
        NSRect room = NSInsetRect(screen.visibleFrame, panel_gap, panel_gap);
        CGFloat x = NSMaxX(room) - width;
        if (shown) {
            NSRect icon = [bar convertRectToScreen:[button convertRect:button.bounds toView:nil]];
            x = MIN(x, MAX(NSMinX(room), round(NSMidX(icon) - width / 2)));
        }
        CGFloat height = MIN(full, NSHeight(room));
        [window setFrame:NSMakeRect(x, NSMaxY(room) - height, width, height) display:YES];
        [window invalidateShadow];
        if (first) connect_window_front((__bridge void *)view);
    });
}
int connect_window_visible(void *view) {
    NSWindow *window = [(__bridge NSView *)view window];
    return window && window.visible && !window.miniaturized;
}
// Hand pages the allocator kept after the window closed back to macOS.
void connect_release_memory(void) { malloc_zone_pressure_relief(NULL, 0); }
int connect_wait_exit(int pid, int ms) {
    for (int waited = 0; waited <= ms; waited += 100) {
        if (kill(pid, 0) != 0 && errno == ESRCH) return 1;
        usleep(100000);
    }
    return 0;
}

// Notices need the signed app bundle; a bare development binary has no notification identity.
static int notify_state;
static BOOL notify_ready(void) {
    return NSBundle.mainBundle.bundleIdentifier != nil && [NSBundle.mainBundle.bundlePath hasSuffix:@".app"];
}
@interface ExiaNotices : NSObject <UNUserNotificationCenterDelegate>
@end
@implementation ExiaNotices
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
    didReceiveNotificationResponse:(UNNotificationResponse *)response
             withCompletionHandler:(void (^)(void))done {
    dispatch_async(dispatch_get_main_queue(), ^{ connect_tray_request(1); });
    done();
}
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions))done {
    done(UNNotificationPresentationOptionBanner | UNNotificationPresentationOptionList);
}
@end
static ExiaNotices *notices;
static void notify_refresh(void) {
    [UNUserNotificationCenter.currentNotificationCenter getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *s) {
        int value = s.authorizationStatus == UNAuthorizationStatusDenied ? 2
                  : s.authorizationStatus == UNAuthorizationStatusNotDetermined ? 0 : 1;
        dispatch_async(dispatch_get_main_queue(), ^{ notify_state = value; });
    }];
}
void connect_notify_setup(int ask) {
    if (!notify_ready()) return;
    UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
    if (!notices) {
        notices = [ExiaNotices new];
        center.delegate = notices;
        [NSNotificationCenter.defaultCenter addObserverForName:NSApplicationDidBecomeActiveNotification
                                                        object:nil queue:nil
                                                    usingBlock:^(NSNotification *n) { (void)n; notify_refresh(); }];
    }
    if (ask) {
        [center requestAuthorizationWithOptions:UNAuthorizationOptionAlert | UNAuthorizationOptionSound
                              completionHandler:^(BOOL granted, NSError *error) { (void)granted; (void)error; notify_refresh(); }];
    } else {
        notify_refresh();
    }
}
int connect_notify_state(void) { return notify_ready() ? notify_state : 0; }
void connect_notify(const char *title, const char *body) {
    if (!notify_ready()) return;
    NSString *heading = [NSString stringWithUTF8String:title];
    NSString *text = [NSString stringWithUTF8String:body];
    if (!heading || !text) return;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (NSApp.isActive && NSApp.keyWindow) return;
        UNMutableNotificationContent *content = [UNMutableNotificationContent new];
        content.title = heading;
        content.body = text;
        content.sound = UNNotificationSound.defaultSound;
        UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:NSUUID.UUID.UUIDString
                                                                              content:content trigger:nil];
        // Asking again only answers with the saved choice; the first time it waits for the person.
        UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
        [center requestAuthorizationWithOptions:UNAuthorizationOptionAlert | UNAuthorizationOptionSound
                              completionHandler:^(BOOL granted, NSError *error) {
            (void)error;
            if (granted) [center addNotificationRequest:request withCompletionHandler:nil];
        }];
    });
}

int connect_login_state(void) {
    if (!notify_ready()) return 0;
    switch (SMAppService.mainAppService.status) {
        case SMAppServiceStatusEnabled: return 1;
        case SMAppServiceStatusRequiresApproval: return 2;
        default: return 0;
    }
}
int connect_login_set(int on) {
    if (!notify_ready()) return 0;
    SMAppService *service = SMAppService.mainAppService;
    NSError *error = nil;
    if (on) {
        [service registerAndReturnError:&error];
        return connect_login_state() != 0;
    }
    if (connect_login_state() == 0) return 1;
    return [service unregisterAndReturnError:&error];
}
void connect_login_settings(void) {
    if (connect_login_state() == 2) [SMAppService openSystemSettingsLoginItems];
}
int connect_login_launch(void) {
    NSAppleEventDescriptor *event = NSAppleEventManager.sharedAppleEventManager.currentAppleEvent;
    return event.eventID == kAEOpenApplication
        && [event paramDescriptorForKeyword:keyAEPropData].enumCodeValue == keyAELaunchedAsLogInItem;
}
