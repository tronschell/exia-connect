#import <AppKit/AppKit.h>
#import <QuartzCore/CAMetalLayer.h>
#import <UserNotifications/UserNotifications.h>
#include <errno.h>
#include <malloc/malloc.h>
#include <signal.h>
#include <unistd.h>

// Rust opens the window on request. The status item lives without a window, so
// Connect drops the window and its graphics memory while it waits in the menu bar.
extern void connect_tray_request(int kind);

// AppKit receives only display names and status text on the GPUI main thread.
@interface ExiaStatus : NSObject <NSMenuDelegate>
@property(strong) NSStatusItem *item;
@property BOOL busy;
@property BOOL offerUpdate;
@property(strong) NSMutableArray<NSMenuItem *> *devices;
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
    menu.delegate = self;
    [self menuNeedsUpdate:menu];
    return menu;
}
- (void)menuNeedsUpdate:(NSMenu *)menu {
    [menu removeAllItems];
    menu.autoenablesItems = NO;
    for (NSMenuItem *device in [self.devices copy]) [menu addItem:device.copy];
    if (self.devices.count == 0)
        [menu addItemWithTitle:@"No connected devices" action:nil keyEquivalent:@""].enabled = NO;
    [menu addItem:NSMenuItem.separatorItem];
    if (self.offerUpdate && !self.busy)
        [menu addItemWithTitle:@"Update All" action:@selector(updateEvery:) keyEquivalent:@""].target = self;
    [menu addItemWithTitle:@"Open Exia Connect" action:@selector(open:) keyEquivalent:@""].target = self;
    NSMenuItem *quit = [menu addItemWithTitle:@"Quit Exia Connect" action:@selector(quit:) keyEquivalent:@"q"];
    quit.target = self;
    quit.enabled = !self.busy;
}
@end

void connect_tray_clear(void) {status.devices=[NSMutableArray array];}
void connect_tray_row(int kind,const char *label,const char *state,int yellow) {
    if (!status) return;
    NSString *name=[NSString stringWithUTF8String:label];
    NSString *value=[NSString stringWithUTF8String:state];
    NSString *title=[NSString stringWithFormat:@"%@    %@",name,value];
    NSMenuItem *item=[[NSMenuItem alloc] initWithTitle:title action:nil keyEquivalent:@""];
    NSString *symbol=kind==2 ? @"tv" : (kind==1 ? @"ipad" : @"iphone");
    if (@available(macOS 11,*)) item.image=[NSImage imageWithSystemSymbolName:symbol accessibilityDescription:symbol];
    NSMutableAttributedString *text=[[NSMutableAttributedString alloc] initWithString:title
        attributes:@{NSForegroundColorAttributeName:NSColor.labelColor,NSFontAttributeName:[NSFont menuFontOfSize:13]}];
    NSColor *color=yellow ? [NSColor colorWithSRGBRed:244/255.0 green:196/255.0 blue:48/255.0 alpha:1] : NSColor.secondaryLabelColor;
    [text addAttribute:NSForegroundColorAttributeName value:color range:NSMakeRange(title.length-value.length,value.length)];
    item.attributedTitle=text;
    item.enabled=NO;
    [status.devices addObject:item];
}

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
    status.item.menu = [status newMenu];

    // Provide the same commands from the application menu, including Command-Q.
    // It stays accessible when a crowded menu bar has hidden our status icon.
    NSMenu *main = NSApp.mainMenu ?: [[NSMenu alloc] initWithTitle:@""];
    NSMenuItem *app = main.itemArray.firstObject;
    if (!app) app = [main addItemWithTitle:@"Exia Connect" action:nil keyEquivalent:@""];
    if (!app.submenu.numberOfItems) app.submenu = [status newMenu];
    if (!NSApp.mainMenu) NSApp.mainMenu = main;
    return 1;
}
void connect_tray_stop(void) {}
void connect_tray_reveal(void) {
    // Defer the AppKit menu tracking loop until GPUI finishes its click handler.
    dispatch_async(dispatch_get_main_queue(), ^{
        NSStatusBarButton *button = status.item.button;
        if (button.window.visible) {
            [button performClick:nil];
        } else {
            [status.item.menu popUpMenuPositioningItem:nil atLocation:NSEvent.mouseLocation inView:nil];
        }
    });
}
void connect_tray_busy(int busy) { status.busy = busy != 0; }
void connect_tray_update_all(int offer) { status.offerUpdate = offer != 0; }
void connect_window_front(void *view) {
    NSWindow *window = [(__bridge NSView *)view window];
    if (!window) return;
    [NSApp unhide:nil];
    [NSApp activateIgnoringOtherApps:YES];
    [window deminiaturize:nil];
    [window makeKeyAndOrderFront:nil];
}
// Connect draws a still list, so two drawables keep up and save a full-size buffer.
void connect_window_lean(void *view) {
    CALayer *layer = [(__bridge NSView *)view layer];
    if ([layer isKindOfClass:CAMetalLayer.class]) ((CAMetalLayer *)layer).maximumDrawableCount = 2;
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
