use windows::{
    core::{IInspectable, HSTRING},
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{ToastNotification, ToastNotificationManager},
};

// A toast with a launch link opens it by protocol activation on every click,
// including from the notification center, where the Activated event below no
// longer reaches Zlack. A banner click may also raise Activated; whichever
// arrives first claims the notification (see handle_notification_link).
pub(super) fn show(
    app_handle: &tauri::AppHandle,
    notification_id: String,
    title: String,
    body: String,
    launch: Option<String>,
) {
    let identifier = app_handle.config().identifier.clone();
    let failed_id = notification_id.clone();
    let scheduling_failed_id = notification_id.clone();
    let xml = super::toast::toast_xml(&title, &body, launch.as_deref());

    let result = app_handle.run_on_main_thread(move || {
        if let Err(error) = show_toast(&identifier, &xml, notification_id) {
            super::remove_pending_notification(&failed_id);
            eprintln!("Zlack: Failed to show toast: {error}");
        }
    });
    if let Err(error) = result {
        super::remove_pending_notification(&scheduling_failed_id);
        eprintln!("Zlack: Failed to schedule toast creation: {error}");
    }
}

fn show_toast(app_id: &str, xml: &str, notification_id: String) -> windows::core::Result<()> {
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&document)?;
    toast.Activated(&TypedEventHandler::<ToastNotification, IInspectable>::new(
        move |_, _| {
            if super::claim_activation(&notification_id) {
                super::dispatch_pending_notification(&notification_id);
            }
            Ok(())
        },
    ))?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_id))?.Show(&toast)
}
