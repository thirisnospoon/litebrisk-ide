pub fn name() -> String {
    let read = |p: &str| std::fs::read_to_string(p).ok();
    if cfg!(target_os = "macos") {
        let version = read("/System/Library/CoreServices/SystemVersion.plist").and_then(|t| mac_version(&t));
        return version.map_or("macOS".into(), |v| format!("macOS {v}"));
    }
    ["/etc/os-release", "/usr/lib/os-release"].iter().find_map(|p| read(p)).and_then(|t| pretty_name(&t)).unwrap_or_else(|| "Linux".into())
}

fn mac_version(plist: &str) -> Option<String> {
    let (_, after) = plist.split_once("<key>ProductVersion</key>")?;
    let (version, _) = after.split_once("<string>")?.1.split_once("</string>")?;
    Some(version.trim().to_string())
}

fn pretty_name(os_release: &str) -> Option<String> {
    let name = os_release.lines().find_map(|l| l.strip_prefix("PRETTY_NAME="))?.trim().trim_matches(['"', '\'']);
    (!name.is_empty()).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_the_systems_say() {
        assert_eq!(pretty_name("NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\n").as_deref(), Some("Ubuntu 24.04.1 LTS"));
        assert_eq!(pretty_name("NAME=x\nPRETTY_NAME=\"\"\n"), None);
        assert_eq!(mac_version("<key>ProductVersion</key>\n\t<string>15.1</string>").as_deref(), Some("15.1"));
        assert_eq!(mac_version("<key>Other</key>"), None);
    }
}
