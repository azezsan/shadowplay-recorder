//! Send to phone: videos and screenshots reach a phone that scans a QR
//! code, over the home network, with no account.
//!
//! - [`home_address`] picks the PC's address on the home network from
//!   its adapters ([`Adapter`], listed by `platform::network_adapters`).
//!   Virtual and VPN adapters are passed over by name.
//! - [`Code`] is the one-time part of the address: 32 hex characters
//!   from 16 random bytes of the system's.
//! - [`qr`] is the address as a QR code.
//! - [`plan`] says how a video is made ready: only H.264 at normal
//!   brightness in an MP4 is sent, anything else is prepared first.
//! - [`Server`] (in `server`) serves the files of one share to one
//!   phone, and its doc comment says exactly what is exposed.
//! - [`page`] is the page the phone shows, and [`State`] what the card
//!   in the app's window says meanwhile.
//!
//! The rules follow the sharing reference of spec #21, "Send to phone".
//! The address and the code are never logged, and neither is a file's
//! name.

mod server;

use std::fmt::Write as _;
use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use server::{Options, Server};

use super::{
    Cut, Encode, MOST_FRAMES, Plan, QUALITY_CAP_1080P, SOUND_BITRATES, SoundPlan, Source, Work,
};

/// How long a code is good for.
pub const LIVES: Duration = Duration::from_secs(10 * 60);
/// How long a connection may take to say what it wants.
pub const HEADER_WAIT: Duration = Duration::from_secs(10);
/// The most connections served at once.
pub const MOST_CONNECTIONS: usize = 8;
/// How far apart "Save all" starts the saves on the phone.
pub const SAVE_ALL_EVERY: Duration = Duration::from_millis(1500);
/// Said when no adapter has an address a phone can reach.
pub const NO_NETWORK: &str = "This PC is not on a network your phone can reach.";
/// The help under the code.
pub const FIREWALL_HELP: &str = "If Windows asks, allow private networks only.";

/// One of the PC's network adapters, as the system describes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Adapter {
    /// The name the user sees, such as `Wi-Fi`.
    pub name: String,
    /// What the driver calls it, such as `Hyper-V Virtual Ethernet Adapter`.
    pub description: String,
    /// It is connected.
    pub up: bool,
    /// The system says it is a tunnel, a dial-up link or the loopback.
    pub tunnel: bool,
    /// It has a gateway: it is the way out to a router.
    pub gateway: bool,
    pub addresses: Vec<Ipv4Addr>,
}

/// Words in an adapter's name or description that mean it is virtual or
/// a VPN: a phone on the home network cannot reach its address.
const NOT_HOME: [&str; 24] = [
    "hyper-v",
    "vethernet",
    "wsl",
    "docker",
    "vmware",
    "virtualbox",
    "vbox",
    "virtual",
    "tailscale",
    "zerotier",
    "wireguard",
    "wintun",
    "openvpn",
    "nordlynx",
    "hamachi",
    "vpn",
    "tunnel",
    "tap-windows",
    "tap adapter",
    "loopback",
    "bluetooth",
    "npcap",
    "teredo",
    "radmin",
];

/// The PC's address on the home network: a private IPv4 address of an
/// adapter that is up and neither virtual nor a VPN, the one with a
/// gateway first. `None` when there is none: [`NO_NETWORK`].
pub fn home_address(adapters: &[Adapter]) -> Option<Ipv4Addr> {
    let usable = |adapter: &&Adapter| {
        let said = format!("{} {}", adapter.name, adapter.description).to_lowercase();
        adapter.up && !adapter.tunnel && !NOT_HOME.iter().any(|word| said.contains(word))
    };
    let address = |adapter: &Adapter| adapter.addresses.iter().copied().find(is_home);
    let usable: Vec<&Adapter> = adapters.iter().filter(usable).collect();
    usable
        .iter()
        .filter(|adapter| adapter.gateway)
        .chain(usable.iter().filter(|adapter| !adapter.gateway))
        .find_map(|adapter| address(adapter))
}

/// Whether `address` is one a home router hands out.
fn is_home(address: &Ipv4Addr) -> bool {
    address.is_private()
}

/// The one-time part of an address: 32 hex characters.
#[derive(Clone, PartialEq, Eq)]
pub struct Code(String);

impl Code {
    /// A new code from the system's random bytes. An error means the
    /// system gave none, and then nothing is served.
    pub fn new() -> io::Result<Self> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        Ok(Self::from_bytes(bytes))
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        let mut code = String::with_capacity(32);
        for byte in bytes {
            let _ = write!(code, "{byte:02x}");
        }
        Self(code)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A QR code: `side` squares each way, dark or light, without the quiet
/// edge around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qr {
    pub side: usize,
    dark: Vec<bool>,
}

impl Qr {
    /// Whether the square in column `x` of row `y` is dark.
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        x < self.side && y < self.side && self.dark[y * self.side + x]
    }
}

/// `text` as a QR code. `None` when it is too long for one.
pub fn qr(text: &str) -> Option<Qr> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    Some(Qr {
        side: code.width(),
        dark: code
            .to_colors()
            .into_iter()
            .map(|colour| colour == qrcode::Color::Dark)
            .collect(),
    })
}

/// What decides whether a video is sent as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Video {
    pub h264: bool,
    /// An HDR recording.
    pub hdr: bool,
    /// The file is an MP4.
    pub mp4: bool,
}

/// How `cut` of a video is made ready for a phone. Only H.264 at normal
/// brightness in an MP4 is sent: a whole video that is one goes as it
/// is, a part of one is cut out without re-encoding (which also makes an
/// MP4 of another kind of file), and anything else is re-encoded at its
/// own size.
pub fn plan(source: &Source, cut: Cut, video: Video) -> Plan {
    let work = if video.h264 && !video.hdr {
        if video.mp4 && cut.is_whole(source.length) {
            Work::AsIs
        } else {
            Work::CutOut
        }
    } else {
        let even = |side: u32| (side / 2 * 2).max(2);
        let (width, height) = (even(source.width), even(source.height));
        let pixels = f64::from(width) * f64::from(height);
        Work::Encode(Encode {
            width,
            height,
            frames_per_second: source.frames_per_second.clamp(1., MOST_FRAMES),
            video_bits: (QUALITY_CAP_1080P * pixels / (1920. * 1080.)) as u64,
            sound: match source.sound {
                None => SoundPlan::Silent,
                Some(sound) if sound.aac => SoundPlan::Keep,
                Some(_) => SoundPlan::Aac(SOUND_BITRATES[0]),
            },
            stricter: false,
        })
    };
    Plan {
        cut,
        work,
        only_the_last: None,
    }
}

/// The file a copy prepared with `plan` is kept in, in the Shared folder
/// of the recordings folder. `None` when the video's own file is sent.
/// A re-encoded copy has `phone` in its name, so that it is never taken
/// for the copy of the same part that Copy made without re-encoding.
pub fn copy_file(
    recordings_folder: &Path,
    video: &Path,
    source: &Source,
    plan: &Plan,
) -> Option<PathBuf> {
    let copy = super::copy_file(
        recordings_folder,
        video,
        source,
        plan,
        super::CopySize::Original,
    )?;
    if !matches!(plan.work, Work::Encode(_)) {
        return Some(copy);
    }
    let name = copy.file_stem()?.to_string_lossy().into_owned();
    Some(copy.with_file_name(name + " phone.mp4"))
}

/// What the card in the app's window says about a share.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The code shows and no phone has opened the page.
    Code,
    /// The phone opened the page.
    Opened,
    /// The phone is saving: this much of all the files, in percent, and
    /// this many of them whole.
    Saving {
        percent: u8,
        saved: usize,
        of: usize,
    },
    /// Every file was saved whole. Nothing is served any more.
    Saved,
    /// The time ran out. Nothing is served any more.
    Expired,
}

impl State {
    /// The state in words.
    pub fn text(self) -> String {
        match self {
            State::Code => "Scan the code with your phone's camera.".into(),
            State::Opened => "Opened on your phone.".into(),
            State::Saving { percent, of: 1, .. } => format!("Saving {percent}%"),
            State::Saving { percent, saved, of } => {
                format!("Saving {percent}% (Saved {saved} of {of})")
            }
            State::Saved => "Saved".into(),
            State::Expired => "Expired".into(),
        }
    }

    /// The share is over: the code is of no use any more.
    pub fn over(self) -> bool {
        matches!(self, State::Saved | State::Expired)
    }
}

/// What kind of thing a file is to a phone, told by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Video,
    Picture,
    Other,
}

/// The content type a file is served as, by its extension.
pub(crate) fn content_type(file: &Path) -> &'static str {
    let extension = file
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase());
    match extension.as_deref() {
        Some("mp4" | "m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        _ => "application/octet-stream",
    }
}

/// Whether `file` is a video by its name: one is looked into before it
/// is sent, a picture goes as it is.
pub fn is_video(file: &Path) -> bool {
    kind(file) == Kind::Video
}

pub(crate) fn kind(file: &Path) -> Kind {
    let content = content_type(file);
    if content.starts_with("video/") {
        Kind::Video
    } else if content.starts_with("image/") {
        Kind::Picture
    } else {
        Kind::Other
    }
}

/// `text` with what HTML reads as markup spelled out.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// The page the phone shows: dark, each file with its player or picture,
/// its name and "Save to phone", and "Save all" above several. A file is
/// named by its number in `names`, from 1, never by its path.
pub(crate) fn page(code: &str, names: &[(String, Kind)]) -> String {
    let mut items = String::new();
    for (place, (name, kind)) in names.iter().enumerate() {
        let number = place + 1;
        let file = format!("/{code}/{number}");
        let shown = match kind {
            Kind::Video => {
                format!(r#"<video controls playsinline preload="metadata" src="{file}"></video>"#)
            }
            Kind::Picture => format!(r#"<img alt="" src="{file}">"#),
            Kind::Other => String::new(),
        };
        let _ = write!(
            items,
            r#"<section>{shown}<p>{name}</p><a class="save" href="{file}/save" download>Save to phone</a></section>"#,
            name = escaped(name),
        );
    }
    let several = names.len() > 1;
    let save_all = if several {
        format!(
            r#"<button id="all" type="button">Save all ({})</button>"#,
            names.len()
        )
    } else {
        String::new()
    };
    let grid = if several { " class=\"grid\"" } else { "" };
    let every = SAVE_ALL_EVERY.as_millis();
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="referrer" content="no-referrer">
<title>From your PC</title>
<style>
body {{ margin: 0; padding: 16px; background: #111; color: #eee; font: 16px system-ui, sans-serif; }}
main {{ max-width: 960px; margin: 0 auto; }}
main.grid {{ display: grid; gap: 16px; grid-template-columns: repeat(auto-fill, minmax(260px, 1fr)); }}
video, img {{ width: 100%; border-radius: 8px; background: #000; }}
p {{ margin: 8px 0; overflow-wrap: anywhere; }}
.save, button {{ display: block; box-sizing: border-box; width: 100%; padding: 14px; border: 0; border-radius: 8px; background: #3b82f6; color: #fff; font: inherit; font-weight: 600; text-align: center; text-decoration: none; }}
button {{ max-width: 960px; margin: 0 auto 16px; }}
</style>
</head>
<body>
{save_all}
<main{grid}>{items}</main>
<script>
var all = document.getElementById("all");
if (all) all.onclick = function () {{
  document.querySelectorAll("a.save").forEach(function (save, place) {{
    setTimeout(function () {{ save.click(); }}, place * {every});
  }});
}};
</script>
</body>
</html>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share::SourceSound;

    fn adapter(name: &str, description: &str, address: [u8; 4]) -> Adapter {
        Adapter {
            name: name.into(),
            description: description.into(),
            up: true,
            tunnel: false,
            gateway: false,
            addresses: vec![Ipv4Addr::from(address)],
        }
    }

    #[test]
    fn the_home_address_is_a_private_one_of_a_real_adapter() {
        let adapters = [
            adapter("Ethernet", "Realtek PCIe GbE", [192, 168, 1, 20]),
            adapter("Wi-Fi", "Intel Wi-Fi 6", [10, 0, 0, 7]),
        ];

        assert_eq!(
            home_address(&adapters),
            Some(Ipv4Addr::new(192, 168, 1, 20))
        );
    }

    #[test]
    fn the_adapter_with_a_gateway_comes_first() {
        let adapters = [
            adapter("Ethernet 2", "USB Ethernet", [192, 168, 50, 2]),
            Adapter {
                gateway: true,
                ..adapter("Wi-Fi", "Intel Wi-Fi 6", [192, 168, 1, 33])
            },
        ];

        assert_eq!(
            home_address(&adapters),
            Some(Ipv4Addr::new(192, 168, 1, 33))
        );
    }

    #[test]
    fn virtual_and_vpn_adapters_are_skipped_by_name() {
        let home = Adapter {
            gateway: false,
            ..adapter("Wi-Fi", "Intel Wi-Fi 6", [192, 168, 1, 33])
        };
        let skipped = [
            (
                "vEthernet (Default Switch)",
                "Hyper-V Virtual Ethernet Adapter",
            ),
            ("vEthernet (WSL)", "Hyper-V Virtual Ethernet Adapter #2"),
            ("Ethernet 3", "Docker Desktop Network"),
            (
                "VMware Network Adapter VMnet8",
                "VMware Virtual Ethernet Adapter",
            ),
            ("Tailscale", "Tailscale Tunnel"),
            ("Ethernet 4", "VirtualBox Host-Only Ethernet Adapter"),
            ("NordLynx", "NordLynx Tunnel"),
            ("Local Area Connection", "TAP-Windows Adapter V9"),
            ("wg0", "WireGuard Tunnel"),
        ];
        for (name, description) in skipped {
            let fake = Adapter {
                gateway: true,
                ..adapter(name, description, [172, 20, 0, 1])
            };

            assert_eq!(
                home_address(&[fake.clone(), home.clone()]),
                Some(Ipv4Addr::new(192, 168, 1, 33)),
                "{name}"
            );
            assert_eq!(home_address(&[fake]), None, "{name}");
        }
    }

    #[test]
    fn an_adapter_that_is_down_a_tunnel_or_not_private_is_no_home_network() {
        let wifi = || adapter("Wi-Fi", "Intel Wi-Fi 6", [192, 168, 1, 33]);
        let down = Adapter {
            up: false,
            ..wifi()
        };
        let tunnel = Adapter {
            tunnel: true,
            ..wifi()
        };
        let public = adapter("Ethernet", "Realtek", [8, 8, 8, 8]);
        let link_local = adapter("Ethernet", "Realtek", [169, 254, 3, 4]);
        let carrier = adapter("Ethernet", "Realtek", [100, 64, 0, 9]);

        assert_eq!(
            home_address(&[down, tunnel, public, link_local, carrier]),
            None
        );
        assert_eq!(home_address(&[]), None);
    }

    #[test]
    fn a_code_is_32_hex_characters_from_16_bytes_and_never_the_same_twice() {
        let code = Code::from_bytes([
            0x00, 0x01, 0x0a, 0xff, 0x10, 0x20, 0x30, 0x40, 0x50, 0x60, 0x70, 0x80, 0x90, 0xa0,
            0xb0, 0xc0,
        ]);
        assert_eq!(code.as_str(), "00010aff102030405060708090a0b0c0");

        let (one, other) = (Code::new().unwrap(), Code::new().unwrap());
        assert_eq!(one.as_str().len(), 32);
        assert!(one.as_str().chars().all(|c| c.is_ascii_hexdigit()));
        assert!(one != other);
    }

    #[test]
    fn an_address_makes_a_qr_code_with_its_three_corner_marks() {
        let code = qr("http://192.168.1.20:51234/00010aff102030405060708090a0b0c0").unwrap();

        // Every QR code is 17 squares and four for each version.
        assert_eq!((code.side - 17) % 4, 0);
        let last = code.side - 1;
        for (x, y) in [(0, 0), (last - 6, 0), (0, last - 6)] {
            // A corner mark: a dark ring, a light ring, a dark middle.
            assert!(code.is_dark(x, y));
            assert!(!code.is_dark(x + 1, y + 1));
            assert!(code.is_dark(x + 3, y + 3));
            assert!(code.is_dark(x + 6, y + 6));
        }
        assert_ne!(Some(code), qr("http://192.168.1.20:51234/other"));
    }

    fn source() -> Source {
        Source {
            bytes: 90_000_000,
            length: Duration::from_secs(60),
            width: 1920,
            height: 1080,
            frames_per_second: 60.,
            sound: Some(SourceSound {
                aac: true,
                bits_per_second: 160_000,
            }),
        }
    }

    const H264: Video = Video {
        h264: true,
        hdr: false,
        mp4: true,
    };

    fn part() -> Cut {
        Cut {
            start: Duration::from_secs(5),
            end: Duration::from_secs(20),
        }
    }

    #[test]
    fn h264_at_normal_brightness_is_sent_as_it_is_and_a_part_of_it_is_cut_out() {
        let whole = Cut::whole(source().length);

        assert_eq!(plan(&source(), whole, H264).work, Work::AsIs);
        assert_eq!(plan(&source(), part(), H264).work, Work::CutOut);
        assert_eq!(plan(&source(), part(), H264).cut, part());
        // Another kind of file is made an MP4 without re-encoding.
        let mkv = Video { mp4: false, ..H264 };
        assert_eq!(plan(&source(), whole, mkv).work, Work::CutOut);
    }

    #[test]
    fn other_videos_are_prepared_as_h264_at_their_own_size() {
        let whole = Cut::whole(source().length);
        let hevc = Video {
            h264: false,
            ..H264
        };
        let hdr = Video { hdr: true, ..H264 };
        let expected = Work::Encode(Encode {
            width: 1920,
            height: 1080,
            frames_per_second: 60.,
            video_bits: 12_000_000,
            sound: SoundPlan::Keep,
            stricter: false,
        });

        assert_eq!(plan(&source(), whole, hevc).work, expected);
        assert_eq!(plan(&source(), whole, hdr).work, expected);
        assert_eq!(plan(&source(), part(), hevc).work, expected);

        // 1440p at 120 pictures a second with Opus sound.
        let big = Source {
            width: 2560,
            height: 1440,
            frames_per_second: 120.,
            sound: Some(SourceSound {
                aac: false,
                bits_per_second: 128_000,
            }),
            ..source()
        };
        assert_eq!(
            plan(&big, whole, hevc).work,
            Work::Encode(Encode {
                width: 2560,
                height: 1440,
                frames_per_second: 60.,
                video_bits: 21_333_333,
                sound: SoundPlan::Aac(192_000),
                stricter: false,
            })
        );
    }

    #[test]
    fn a_prepared_copy_is_kept_in_the_shared_folder_under_a_name_of_its_own() {
        let (folder, video) = (Path::new("videos"), Path::new("videos/Deadlock/a.mp4"));
        let whole = Cut::whole(source().length);
        let hevc = Video {
            h264: false,
            ..H264
        };
        let file =
            |cut, video_is| copy_file(folder, video, &source(), &plan(&source(), cut, video_is));

        assert_eq!(file(whole, H264), None);
        assert_eq!(
            file(part(), H264),
            Some(PathBuf::from(
                "videos/Shared/a (0.05.0-0.20.0) c9585a06.mp4"
            ))
        );
        assert_eq!(
            file(whole, hevc),
            Some(PathBuf::from("videos/Shared/a c9585a06 phone.mp4"))
        );
        assert_eq!(
            file(part(), hevc),
            Some(PathBuf::from(
                "videos/Shared/a (0.05.0-0.20.0) c9585a06 phone.mp4"
            ))
        );
    }

    #[test]
    fn the_card_says_each_state_in_words() {
        let saving = |saved, of| State::Saving {
            percent: 40,
            saved,
            of,
        };

        assert_eq!(saving(2, 5).text(), "Saving 40% (Saved 2 of 5)");
        assert_eq!(saving(0, 1).text(), "Saving 40%");
        assert_eq!(State::Saved.text(), "Saved");
        assert_eq!(State::Expired.text(), "Expired");
        assert!(State::Saved.over() && State::Expired.over());
        assert!(!State::Code.over() && !State::Opened.over() && !saving(1, 2).over());
    }

    #[test]
    fn the_phone_page_shows_one_file_with_save_to_phone() {
        let page = page("c0de", &[("a <b>.mp4".into(), Kind::Video)]);

        assert!(page.contains(r#"<video controls playsinline preload="metadata" src="/c0de/1">"#));
        assert!(page.contains(r#"href="/c0de/1/save" download>Save to phone</a>"#));
        // A name is text, never markup.
        assert!(page.contains("a &lt;b&gt;.mp4"));
        assert!(!page.contains("<b>"));
        assert!(!page.contains("Save all"));
    }

    #[test]
    fn the_phone_page_shows_several_files_in_a_grid_with_save_all() {
        let names = [
            ("a.mp4".to_string(), Kind::Video),
            ("b.png".to_string(), Kind::Picture),
            ("c.mp4".to_string(), Kind::Video),
        ];

        let page = page("c0de", &names);

        assert!(page.contains("Save all (3)"));
        assert!(page.contains(r#"<main class="grid">"#));
        assert!(page.contains(r#"<img alt="" src="/c0de/2">"#));
        assert_eq!(page.matches("Save to phone").count(), 3);
        // Save all starts the saves a second and a half apart.
        assert!(page.contains("place * 1500"));
    }
}
