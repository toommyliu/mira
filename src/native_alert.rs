use objc2::MainThreadMarker;
use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn, NSAlertStyle, NSView};
use objc2_foundation::{NSString, ns_string};

pub(crate) fn alert(
    main: MainThreadMarker,
    style: NSAlertStyle,
    message: &str,
    detail: Option<&str>,
    buttons: &[&str],
) -> bool {
    let alert = NSAlert::new(main);
    alert.setAlertStyle(style);
    // Any accessory view, even an empty one, keeps AppKit from centering alerts with short text.
    alert.setAccessoryView(Some(&NSView::new(main)));
    alert.setMessageText(&NSString::from_str(message));
    if let Some(detail) = detail {
        alert.setInformativeText(&NSString::from_str(detail));
    }
    for (index, title) in buttons.iter().enumerate() {
        let button = alert.addButtonWithTitle(&NSString::from_str(title));
        if index > 0 && index == buttons.len() - 1 {
            button.setKeyEquivalent(ns_string!("\u{1b}"));
        }
    }
    alert.runModal() == NSAlertFirstButtonReturn
}
