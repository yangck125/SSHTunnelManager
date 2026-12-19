//go:build darwin

#import <Cocoa/Cocoa.h>
#import <WebKit/WebKit.h>
#import "macos.h"

// Send minimized windows back to the status item instead of creating Dock tiles.
@interface TunnelWindow : NSWindow
@end

@implementation TunnelWindow
- (void)miniaturize:(id)sender {
    [self orderOut:sender];
}
@end

// WebKit handles clicks across the full content view, including empty space.
@interface WindowDragArea : NSView
@end

@implementation WindowDragArea
- (void)mouseDown:(NSEvent *)event {
    [self.window performWindowDragWithEvent:event];
}
@end

// Use the app's tunnel arch and road as a monochrome menu bar template.
static NSImage *tunnelStatusIcon(void) {
    NSImage *icon = [NSImage imageWithSize:NSMakeSize(18, 18) flipped:NO drawingHandler:^BOOL(NSRect rect) {
        [NSColor.blackColor set];
        NSBezierPath *arch = [NSBezierPath bezierPath];
        arch.lineWidth = 2.4;
        arch.lineCapStyle = NSLineCapStyleRound;
        [arch moveToPoint:NSMakePoint(2.5, 3)];
        [arch lineToPoint:NSMakePoint(2.5, 9)];
        [arch appendBezierPathWithArcWithCenter:NSMakePoint(9, 9) radius:6.5
                                      startAngle:180 endAngle:0 clockwise:YES];
        [arch lineToPoint:NSMakePoint(15.5, 3)];
        [arch stroke];

        NSBezierPath *road = [NSBezierPath bezierPath];
        [road moveToPoint:NSMakePoint(6.5, 2)];
        [road lineToPoint:NSMakePoint(8.4, 8.5)];
        [road lineToPoint:NSMakePoint(9.6, 8.5)];
        [road lineToPoint:NSMakePoint(11.5, 2)];
        [road closePath];
        [road fill];
        return YES;
    }];
    icon.template = YES;
    return icon;
}

@interface SSHTunnelManagerAppDelegate : NSObject <NSApplicationDelegate, WKNavigationDelegate, WKUIDelegate>
@property(nonatomic, strong) NSWindow *window;
@property(nonatomic, strong) NSStatusItem *statusItem;
@property(nonatomic, assign) uintptr_t manager;
@property(nonatomic, strong) WKWebView *webView;
@property(nonatomic, copy) NSString *startURL;
@property(nonatomic, assign) BOOL startMinimized;
@end

@implementation SSHTunnelManagerAppDelegate

- (void)installStatusItem {
    self.statusItem = [NSStatusBar.systemStatusBar statusItemWithLength:NSSquareStatusItemLength];
    self.statusItem.autosaveName = @"SSHTunnelManager";
    self.statusItem.button.image = tunnelStatusIcon();
    self.statusItem.button.toolTip = @"SSHTunnelManager";
    [self.statusItem.button setAccessibilityLabel:@"SSHTunnelManager"];
    self.statusItem.button.target = self;
    self.statusItem.button.action = @selector(statusItemClicked:);
    [self.statusItem.button sendActionOn:NSEventMaskLeftMouseUp | NSEventMaskRightMouseUp];
}

- (void)statusItemClicked:(NSStatusBarButton *)button {
    NSEvent *event = NSApp.currentEvent;
    if (event.type != NSEventTypeRightMouseUp && !(event.modifierFlags & NSEventModifierFlagControl)) {
        [self showWindow:button];
        return;
    }

    NSMenu *menu = [[NSMenu alloc] initWithTitle:@"SSHTunnelManager"];
    NSMenuItem *show = [menu addItemWithTitle:@"显示主窗口" action:@selector(showWindow:) keyEquivalent:@""];
    show.target = self;
    [menu addItem:NSMenuItem.separatorItem];
    NSMenuItem *quit = [menu addItemWithTitle:@"退出 SSHTunnelManager" action:@selector(quitApp:) keyEquivalent:@""];
    quit.target = self;
    CGFloat bottom = button.isFlipped ? NSMaxY(button.bounds) : NSMinY(button.bounds);
    [menu popUpMenuPositioningItem:nil atLocation:NSMakePoint(0, bottom) inView:button];
}

- (void)quitApp:(id)sender {
    [NSApp terminate:sender];
}

- (void)showWindow:(id)sender {
    [NSApp activateIgnoringOtherApps:YES];
    if (self.window.miniaturized) {
        [self.window deminiaturize:nil];
    }
    [self.window makeKeyAndOrderFront:nil];
}

- (BOOL)applicationShouldHandleReopen:(NSApplication *)sender hasVisibleWindows:(BOOL)visible {
    [self showWindow:sender];
    return NO;
}

- (void)applicationDidFinishLaunching:(NSNotification *)notification {
    NSApplication *app = NSApplication.sharedApplication;
    [app setActivationPolicy:NSApplicationActivationPolicyAccessory];

    NSMenu *mainMenu = [[NSMenu alloc] initWithTitle:@""];
    NSMenuItem *appMenuItem = [[NSMenuItem alloc] initWithTitle:@"" action:nil keyEquivalent:@""];
    [mainMenu addItem:appMenuItem];
    NSMenu *appMenu = [[NSMenu alloc] initWithTitle:@"SSHTunnelManager"];
    [appMenu addItemWithTitle:@"关于 SSHTunnelManager" action:@selector(orderFrontStandardAboutPanel:) keyEquivalent:@""];
    [appMenu addItemWithTitle:@"关闭窗口" action:@selector(performClose:) keyEquivalent:@"w"];
    [appMenu addItemWithTitle:@"隐藏窗口" action:@selector(performMiniaturize:) keyEquivalent:@"m"];
    [appMenu addItem:[NSMenuItem separatorItem]];
    [appMenu addItemWithTitle:@"退出 SSHTunnelManager" action:@selector(terminate:) keyEquivalent:@"q"];
    [appMenuItem setSubmenu:appMenu];
    [app setMainMenu:mainMenu];

    NSRect frame = NSMakeRect(0, 0, 1040, 760);
    NSUInteger style = NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                       NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable |
                       NSWindowStyleMaskFullSizeContentView;
    self.window = [[TunnelWindow alloc] initWithContentRect:frame
                                               styleMask:style
                                                 backing:NSBackingStoreBuffered
                                                   defer:NO];
    self.window.title = @"SSH Tunnel Manager";
    self.window.releasedWhenClosed = NO;
    self.window.titleVisibility = NSWindowTitleHidden;
    self.window.titlebarAppearsTransparent = YES;
    self.window.titlebarSeparatorStyle = NSTitlebarSeparatorStyleNone;
    // Align the traffic lights with the shared toolbar rendered by WebKit.
    self.window.toolbarStyle = NSWindowToolbarStyleUnified;
    self.window.toolbar = [[NSToolbar alloc] initWithIdentifier:@"MainToolbar"];
    self.window.minSize = NSMakeSize(760, 520);
    [self.window center];

    WKWebViewConfiguration *configuration = [[WKWebViewConfiguration alloc] init];
    configuration.websiteDataStore = WKWebsiteDataStore.defaultDataStore;
    self.webView = [[WKWebView alloc] initWithFrame:self.window.contentView.bounds configuration:configuration];
    self.webView.autoresizingMask = NSViewWidthSizable | NSViewHeightSizable;
    self.webView.navigationDelegate = self;
    self.webView.UIDelegate = self;
    [self.window.contentView addSubview:self.webView];

    // Keep the drag strip above sheet controls and clear of both button groups.
    NSView *content = self.window.contentView;
    WindowDragArea *dragArea = [[WindowDragArea alloc] init];
    dragArea.translatesAutoresizingMaskIntoConstraints = NO;
    [content addSubview:dragArea];
    [NSLayoutConstraint activateConstraints:@[
        [dragArea.topAnchor constraintEqualToAnchor:content.topAnchor],
        [dragArea.heightAnchor constraintEqualToConstant:32],
        [dragArea.leadingAnchor constraintEqualToAnchor:content.leadingAnchor constant:96],
        [dragArea.trailingAnchor constraintEqualToAnchor:content.centerXAnchor constant:180],
    ]];

    NSURL *url = [NSURL URLWithString:self.startURL ?: @""];
    if (url != nil) {
        [self.webView loadRequest:[NSURLRequest requestWithURL:url]];
    }

    [self installStatusItem];
    if (!self.startMinimized) {
        [self showWindow:nil];
    }
}

- (void)applicationWillTerminate:(NSNotification *)notification {
    // AppKit exits the process without returning through Go's deferred shutdown.
    [NSStatusBar.systemStatusBar removeStatusItem:self.statusItem];
    macShutdown(self.manager);
}

- (BOOL)applicationShouldTerminateAfterLastWindowClosed:(NSApplication *)sender {
    return !macHideOnClose(self.manager);
}

- (void)webView:(WKWebView *)webView decidePolicyForNavigationAction:(WKNavigationAction *)navigationAction
 decisionHandler:(void (^)(WKNavigationActionPolicy))decisionHandler {
    NSURL *url = navigationAction.request.URL;
    if (url != nil && ![url.host isEqualToString:@"127.0.0.1"] && ![url.host isEqualToString:@"localhost"]) {
        [[NSWorkspace sharedWorkspace] openURL:url];
        decisionHandler(WKNavigationActionPolicyCancel);
        return;
    }
    decisionHandler(WKNavigationActionPolicyAllow);
}

- (void)webView:(WKWebView *)webView runJavaScriptAlertPanelWithMessage:(NSString *)message
 initiatedByFrame:(WKFrameInfo *)frame completionHandler:(void (^)(void))completionHandler {
    NSAlert *alert = [[NSAlert alloc] init];
    alert.messageText = message ?: @"";
    [alert addButtonWithTitle:@"好"];
    [alert beginSheetModalForWindow:self.window completionHandler:^(NSModalResponse returnCode) {
        completionHandler();
    }];
}

@end

static SSHTunnelManagerAppDelegate *macDelegate = nil;

void macRunURL(const char *url, int startMinimized, uintptr_t manager) {
    @autoreleasepool {
        NSApplication *app = NSApplication.sharedApplication;
        macDelegate = [[SSHTunnelManagerAppDelegate alloc] init];
        macDelegate.manager = manager;
        macDelegate.startURL = [NSString stringWithUTF8String:url ?: ""];
        macDelegate.startMinimized = (startMinimized != 0);
        app.delegate = macDelegate;
        [app run];
        macDelegate = nil;
    }
}

void macRequestQuit(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        [NSApplication.sharedApplication terminate:nil];
    });
}
