//! Desktop notifications, for when Rofiant isn't the app in use.
use std::process::Command;

pub fn send(title: &str, body: &str) -> Result<(), String> {
    if cfg!(test) {
        // Tests shouldn't pop up on the developer's desktop.
        return Ok(());
    }
    let mut command = Command::new("notify-send");
    command.args(["--app-name", "Rofiant Monitor"]);
    let icon = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/logo-large.png");
    // Downloads install the icon under the app's ID instead.
    let icon = if std::path::Path::new(icon).is_file() { icon } else { "ca.rofiant.performance" };
    command.args(["--icon", icon]);
    let out = command
        .args(["--", title, &escape(body)])
        .output()
        .map_err(|_| "Desktop notifications need notify-send. Install the libnotify package.")?;
    if out.status.success() {
        Ok(())
    } else {
        Err("Your desktop didn't accept the notification. Check that a notification app is running.".into())
    }
}

/// Notifications can contain markup, and an app's name shouldn't be read as any.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_are_not_markup() {
        assert_eq!(super::escape("<b>A & B</b>"), "&lt;b&gt;A &amp; B&lt;/b&gt;");
    }
}
