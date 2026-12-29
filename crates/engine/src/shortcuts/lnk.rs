//! A Windows shortcut (`.lnk`) writer following [MS-SHLLINK] (Shell Link
//! Binary File Format, v8.0), in place of the `IShellLink` + `IPersistFile`
//! calls of Prism 12.0.0 `FileSystem.cpp` (`createShortcut`, `Q_OS_WIN`):
//! `SetPath(target)`, `SetArguments(args)`, `SetWorkingDirectory(target's
//! folder)`, `SetIconLocation(icon, 0)`. Prism sets no description.
//!
//! The target is given by a `LinkInfo` structure (a local path on a fixed
//! volume, in ANSI and Unicode), not by a `LinkTargetIDList`, which needs the
//! shell's item IDs; Windows resolves a link through either (D-042). Strings
//! are Unicode (`IsUnicode`).
//!
//! [MS-SHLLINK]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-shllink/

/// §2.1 `LinkCLSID`: 00021401-0000-0000-C000-000000000046.
pub const LINK_CLSID: [u8; 16] = [0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46];

/// §2.1.1 `LinkFlags`.
pub mod flags {
    pub const HAS_LINK_TARGET_ID_LIST: u32 = 1 << 0;
    pub const HAS_LINK_INFO: u32 = 1 << 1;
    pub const HAS_NAME: u32 = 1 << 2;
    pub const HAS_RELATIVE_PATH: u32 = 1 << 3;
    pub const HAS_WORKING_DIR: u32 = 1 << 4;
    pub const HAS_ARGUMENTS: u32 = 1 << 5;
    pub const HAS_ICON_LOCATION: u32 = 1 << 6;
    pub const IS_UNICODE: u32 = 1 << 7;
}

/// §2.1.2 `FILE_ATTRIBUTE_ARCHIVE`, what an executable usually carries.
pub const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;
/// §2.1 `SW_SHOWNORMAL`
pub const SW_SHOWNORMAL: u32 = 1;
/// §2.3.1 `DRIVE_FIXED`
pub const DRIVE_FIXED: u32 = 3;
/// §2.3 `VolumeIDAndLocalBasePath`
pub const VOLUME_ID_AND_LOCAL_BASE_PATH: u32 = 1;

/// What the shortcut holds (the `IShellLink` setters Prism calls).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShellLink {
    /// The absolute target (`SetPath`), with `\` separators.
    pub target: String,
    /// `SetArguments`
    pub arguments: String,
    /// `SetWorkingDirectory`
    pub working_dir: String,
    /// `SetIconLocation(icon, 0)`; empty = none.
    pub icon: String,
    /// The target's attributes, size (low 32 bits) and times (FILETIME), as
    /// the shell stores them from the file.
    pub attributes: u32,
    pub file_size: u32,
    pub creation_time: u64,
    pub access_time: u64,
    pub write_time: u64,
}

/// A FILETIME (100 ns since 1601-01-01 UTC) from a system time; 0 if before.
pub fn filetime(time: std::time::SystemTime) -> u64 {
    const UNIX_TO_1601: u64 = 11_644_473_600;
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => (d.as_secs() + UNIX_TO_1601) * 10_000_000 + u64::from(d.subsec_nanos() / 100),
        Err(_) => 0,
    }
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// A system-code-page string with only what every code page shares: ASCII,
/// `?` for the rest (the Unicode copy is authoritative).
fn ansi(text: &str) -> Vec<u8> {
    text.chars().map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect()
}

/// §2.4 a `StringData` entry: a character count, then UTF-16LE, no NUL.
fn string_data(out: &mut Vec<u8>, text: &str) {
    let units = utf16(text);
    out.extend_from_slice(&(units.len() as u16).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
}

/// §2.3 `LinkInfo` with a `VolumeID` (fixed drive, no serial, no label), the
/// local base path in ANSI and Unicode, and empty common path suffixes.
fn link_info(target: &str) -> Vec<u8> {
    const HEADER: u32 = 0x24; // with the Unicode offsets
    let volume: Vec<u8> = [17u32.to_le_bytes(), DRIVE_FIXED.to_le_bytes(), 0u32.to_le_bytes(), 0x10u32.to_le_bytes()].concat().into_iter().chain([0u8]).collect();
    let mut base = ansi(target);
    base.push(0);
    let suffix = [0u8];
    let mut base_unicode: Vec<u8> = utf16(target).into_iter().flat_map(u16::to_le_bytes).collect();
    base_unicode.extend_from_slice(&[0, 0]);
    let suffix_unicode = [0u8, 0];

    let volume_offset = HEADER;
    let base_offset = volume_offset + volume.len() as u32;
    let suffix_offset = base_offset + base.len() as u32;
    let base_unicode_offset = suffix_offset + suffix.len() as u32;
    let suffix_unicode_offset = base_unicode_offset + base_unicode.len() as u32;
    let size = suffix_unicode_offset + suffix_unicode.len() as u32;

    let mut out = Vec::with_capacity(size as usize);
    for field in [size, HEADER, VOLUME_ID_AND_LOCAL_BASE_PATH, volume_offset, base_offset, 0, suffix_offset, base_unicode_offset, suffix_unicode_offset] {
        out.extend_from_slice(&field.to_le_bytes());
    }
    out.extend_from_slice(&volume);
    out.extend_from_slice(&base);
    out.extend_from_slice(&suffix);
    out.extend_from_slice(&base_unicode);
    out.extend_from_slice(&suffix_unicode);
    debug_assert_eq!(out.len(), size as usize);
    out
}

/// The `.lnk` file's bytes.
pub fn shell_link(link: &ShellLink) -> Vec<u8> {
    let mut link_flags = flags::HAS_LINK_INFO | flags::IS_UNICODE;
    if !link.working_dir.is_empty() {
        link_flags |= flags::HAS_WORKING_DIR;
    }
    if !link.arguments.is_empty() {
        link_flags |= flags::HAS_ARGUMENTS;
    }
    if !link.icon.is_empty() {
        link_flags |= flags::HAS_ICON_LOCATION;
    }

    // §2.1 ShellLinkHeader, 76 bytes.
    let mut out = Vec::new();
    out.extend_from_slice(&0x4Cu32.to_le_bytes());
    out.extend_from_slice(&LINK_CLSID);
    out.extend_from_slice(&link_flags.to_le_bytes());
    out.extend_from_slice(&link.attributes.to_le_bytes());
    for time in [link.creation_time, link.access_time, link.write_time] {
        out.extend_from_slice(&time.to_le_bytes());
    }
    out.extend_from_slice(&link.file_size.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes()); // IconIndex: SetIconLocation(…, 0)
    out.extend_from_slice(&SW_SHOWNORMAL.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // HotKey
    out.extend_from_slice(&[0; 10]); // Reserved1-3

    out.extend_from_slice(&link_info(&link.target));

    // §2.4 StringData, in the spec's order (no NAME_STRING, no RELATIVE_PATH).
    if !link.working_dir.is_empty() {
        string_data(&mut out, &link.working_dir);
    }
    if !link.arguments.is_empty() {
        string_data(&mut out, &link.arguments);
    }
    if !link.icon.is_empty() {
        string_data(&mut out, &link.icon);
    }

    // §2.5 ExtraData: only the TerminalBlock.
    out.extend_from_slice(&0u32.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u32_at(b: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
    }

    fn u16_at(b: &[u8], at: usize) -> u16 {
        u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
    }

    /// A NUL-terminated ANSI string at `at`.
    fn cstr(b: &[u8], at: usize) -> String {
        let end = b[at..].iter().position(|&c| c == 0).unwrap();
        String::from_utf8(b[at..at + end].to_vec()).unwrap()
    }

    /// A NUL-terminated UTF-16LE string at `at`.
    fn wstr(b: &[u8], at: usize) -> String {
        let units: Vec<u16> = b[at..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&u| u != 0).collect();
        String::from_utf16(&units).unwrap()
    }

    /// A StringData entry at `at`: its text and the offset after it.
    fn string_data_at(b: &[u8], at: usize) -> (String, usize) {
        let n = u16_at(b, at) as usize;
        let units: Vec<u16> = (0..n).map(|i| u16_at(b, at + 2 + 2 * i)).collect();
        (String::from_utf16(&units).unwrap(), at + 2 + 2 * n)
    }

    fn sample() -> ShellLink {
        ShellLink {
            target: r"C:\Program Files\Launcher\launcher.exe".into(),
            arguments: r#"--launch 5e0c6b0e-1c1b-4c1e-9b8f-000000000000 --world "My World""#.into(),
            working_dir: r"C:\Program Files\Launcher".into(),
            icon: r"C:\Users\Zoë\AppData\Roaming\Launcher\instances\1.21\icon.ico".into(),
            attributes: FILE_ATTRIBUTE_ARCHIVE,
            file_size: 123_456,
            creation_time: 1,
            access_time: 2,
            write_time: 133_000_000_000_000_000,
        }
    }

    #[test]
    fn header_follows_the_spec() {
        let b = shell_link(&sample());
        // HeaderSize, LinkCLSID
        assert_eq!(u32_at(&b, 0), 0x4C);
        assert_eq!(&b[4..20], &[0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46]);
        // LinkFlags: HasLinkInfo | HasWorkingDir | HasArguments | HasIconLocation | IsUnicode
        assert_eq!(u32_at(&b, 20), 0x02 | 0x10 | 0x20 | 0x40 | 0x80);
        assert_eq!(u32_at(&b, 24), 0x20);
        assert_eq!(u64::from_le_bytes(b[28..36].try_into().unwrap()), 1);
        assert_eq!(u64::from_le_bytes(b[36..44].try_into().unwrap()), 2);
        assert_eq!(u64::from_le_bytes(b[44..52].try_into().unwrap()), 133_000_000_000_000_000);
        assert_eq!(u32_at(&b, 52), 123_456); // FileSize
        assert_eq!(u32_at(&b, 56), 0); // IconIndex
        assert_eq!(u32_at(&b, 60), 1); // ShowCommand SW_SHOWNORMAL
        assert_eq!(&b[64..76], &[0; 12]); // HotKey, Reserved1-3
    }

    #[test]
    fn link_info_and_string_data_follow_the_spec() {
        let link = sample();
        let b = shell_link(&link);
        // No LinkTargetIDList: LinkInfo starts right after the header.
        let li = 76;
        let size = u32_at(&b, li) as usize;
        assert_eq!(u32_at(&b, li + 4), 0x24); // LinkInfoHeaderSize with Unicode offsets
        assert_eq!(u32_at(&b, li + 8), 1); // VolumeIDAndLocalBasePath
        let volume = li + u32_at(&b, li + 12) as usize;
        assert_eq!(u32_at(&b, volume), 0x11); // VolumeIDSize
        assert_eq!(u32_at(&b, volume + 4), 3); // DRIVE_FIXED
        assert_eq!(u32_at(&b, volume + 12), 0x10); // VolumeLabelOffset
        assert_eq!(b[volume + 16], 0); // empty label
        assert_eq!(cstr(&b, li + u32_at(&b, li + 16) as usize), link.target);
        assert_eq!(u32_at(&b, li + 20), 0); // CommonNetworkRelativeLinkOffset
        assert_eq!(cstr(&b, li + u32_at(&b, li + 24) as usize), "");
        assert_eq!(wstr(&b, li + u32_at(&b, li + 28) as usize), link.target);
        assert_eq!(wstr(&b, li + u32_at(&b, li + 32) as usize), "");

        // StringData: WORKING_DIR, COMMAND_LINE_ARGUMENTS, ICON_LOCATION.
        let (dir, at) = string_data_at(&b, li + size);
        let (args, at) = string_data_at(&b, at);
        let (icon, at) = string_data_at(&b, at);
        assert_eq!((dir.as_str(), args.as_str(), icon.as_str()), (link.working_dir.as_str(), link.arguments.as_str(), link.icon.as_str()));
        // ExtraData: the TerminalBlock, then the end.
        assert_eq!(&b[at..], &[0, 0, 0, 0]);
    }

    #[test]
    fn non_ascii_targets_keep_their_unicode_path() {
        let link = ShellLink { target: r"C:\Jogos\Lançador\bora.exe".into(), ..Default::default() };
        let b = shell_link(&link);
        // Only HasLinkInfo | IsUnicode: no empty strings are written.
        assert_eq!(u32_at(&b, 20), 0x82);
        let li = 76;
        assert_eq!(cstr(&b, li + u32_at(&b, li + 16) as usize), r"C:\Jogos\Lan?ador\bora.exe");
        assert_eq!(wstr(&b, li + u32_at(&b, li + 28) as usize), link.target);
        assert_eq!(&b[li + u32_at(&b, li) as usize..], &[0, 0, 0, 0]);
    }

    #[test]
    fn filetime_counts_from_1601() {
        assert_eq!(filetime(std::time::UNIX_EPOCH), 116_444_736_000_000_000);
        assert_eq!(filetime(std::time::UNIX_EPOCH + std::time::Duration::from_nanos(1_000_000_150)), 116_444_736_010_000_001);
    }
}
