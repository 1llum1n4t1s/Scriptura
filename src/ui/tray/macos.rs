use std::cell::RefCell;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2::{AnyThread, DefinedClass, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSEventMask, NSEventModifierFlags,
    NSEventTrackingRunLoopMode, NSEventType, NSImage, NSMenu, NSMenuItem, NSSquareStatusItemLength,
    NSStatusBar, NSStatusBarButton,
};
use objc2_foundation::{
    MainThreadMarker, NSData, NSDate, NSDefaultRunLoopMode, NSObject, NSRunLoop, NSSize, NSString,
    NSTimer, ns_string,
};

use super::Control;

/// メニューとクリックの受け手が持つ状態。`control` は `run` の呼び出しの間だけ有効な参照を、
/// 受け手より長く生きる形（`run` の中で受け手を先に解放する）で渡す。
struct TargetState {
    control: *const Control,
    tracking_menu: RefCell<Option<Retained<NSMenu>>>,
}

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetState]
    struct TrayTarget;

    impl TrayTarget {
        #[unsafe(method(openManager:))]
        fn open_manager(&self, _sender: &AnyObject) {
            self.control().open();
        }

        #[unsafe(method(checkUpdates:))]
        fn check_updates(&self, _sender: &AnyObject) {
            self.control().check_updates();
        }

        #[unsafe(method(quitResident:))]
        fn quit_resident(&self, _sender: &AnyObject) {
            self.control().quit();
        }

        #[unsafe(method(checkStopped:))]
        fn check_stopped(&self, _sender: &AnyObject) {
            if self.control().is_stopped()
                && let Some(menu) = self.ivars().tracking_menu.borrow().as_ref()
            {
                menu.cancelTracking();
            }
        }

        #[unsafe(method(handleClick:))]
        fn handle_click(&self, sender: &NSStatusBarButton) {
            let app = NSApplication::sharedApplication(self.mtm());
            if let Some(event) = app.currentEvent()
                && (event.r#type() == NSEventType::RightMouseUp
                    || event.modifierFlags().contains(NSEventModifierFlags::Control))
            {
                let menu = self.menu();
                self.ivars().tracking_menu.replace(Some(menu.clone()));
                let timer = unsafe {
                    let timer = NSTimer::timerWithTimeInterval_target_selector_userInfo_repeats(
                        0.1,
                        self,
                        sel!(checkStopped:),
                        None,
                        true,
                    );
                    NSRunLoop::currentRunLoop()
                        .addTimer_forMode(&timer, NSEventTrackingRunLoopMode);
                    timer
                };
                NSMenu::popUpContextMenu_withEvent_forView(&menu, &event, sender);
                timer.invalidate();
                self.ivars().tracking_menu.take();
            } else {
                self.control().open();
            }
        }
    }
);

impl TrayTarget {
    fn control(&self) -> &Control {
        unsafe { &*self.ivars().control }
    }

    fn new(mtm: MainThreadMarker, control: &Control) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetState {
            control,
            tracking_menu: RefCell::new(None),
        });
        unsafe { msg_send![super(this), init] }
    }

    fn menu(&self) -> Retained<NSMenu> {
        let menu = NSMenu::initWithTitle(NSMenu::alloc(self.mtm()), ns_string!("Scriptura"));
        menu.setAutoenablesItems(false);
        let mut items = vec![(crate::t!("ui.tray.open"), sel!(openManager:))];
        if self.control().can_check_updates() {
            items.push((crate::t!("ui.tray.check_updates"), sel!(checkUpdates:)));
        }
        items.push((crate::t!("ui.tray.quit"), sel!(quitResident:)));
        for (title, action) in items {
            if action == sel!(quitResident:) {
                menu.addItem(&NSMenuItem::separatorItem(self.mtm()));
            }
            let item = unsafe {
                let item = NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(self.mtm()),
                    &NSString::from_str(title),
                    Some(action),
                    ns_string!(""),
                );
                item.setTarget(Some(self));
                item
            };
            menu.addItem(&item);
        }
        menu
    }
}

/// 既に常駐している Scriptura を探して「開く」を頼む仕組みは、macOS には無い（常に false）。
/// 2 つ目の起動は、ポートが使用中という通常のエラーで終わる。
pub fn notify_existing(_open: bool) -> bool {
    false
}

/// メニューバーに項目を出し、サーバーが止まるまでイベントを処理する。メインスレッドで呼ぶ。
/// 失敗は短い英語の理由で返す（呼び出し元が利用者向けの文に入れる）。
pub fn run(control: &Control) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("the status item needs the main thread")?;
    autoreleasepool(|_| {
        let app = NSApplication::sharedApplication(mtm);
        if !app.setActivationPolicy(NSApplicationActivationPolicy::Accessory) {
            return Err("the activation policy could not be set".to_string());
        }
        app.finishLaunching();

        let target = TrayTarget::new(mtm, control);
        let status_bar = NSStatusBar::systemStatusBar();
        let status_item = status_bar.statusItemWithLength(NSSquareStatusItemLength);
        let Some(button) = status_item.button(mtm) else {
            status_bar.removeStatusItem(&status_item);
            return Err("the status item has no button".to_string());
        };
        let data = NSData::with_bytes(include_bytes!("../../../assets/icons/icon-32.png"));
        match NSImage::initWithData(NSImage::alloc(), &data) {
            Some(image) => {
                image.setSize(NSSize::new(18.0, 18.0));
                button.setImage(Some(&image));
            }
            None => button.setTitle(&NSString::from_str("S")),
        }
        button.setToolTip(Some(&NSString::from_str(crate::t!("ui.tray.tooltip"))));
        button.sendActionOn(NSEventMask::LeftMouseUp | NSEventMask::RightMouseUp);
        unsafe {
            button.setTarget(Some(&target));
            button.setAction(Some(sel!(handleClick:)));
        }

        while !control.is_stopped() {
            autoreleasepool(|_| {
                let deadline = NSDate::dateWithTimeIntervalSinceNow(0.1);
                let mode = unsafe { NSDefaultRunLoopMode };
                if let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&deadline),
                    mode,
                    true,
                ) {
                    app.sendEvent(&event);
                }
            });
        }

        unsafe {
            button.setAction(None);
            button.setTarget(None);
        }
        status_bar.removeStatusItem(&status_item);
        drop(target);
        Ok(())
    })
}
