//! The temporary link as a person uses it: the tile in the share panel,
//! the upload followed on the status line, and the link on the
//! clipboard. Streamable is the fake page of `posting::tests`: no test
//! reaches the real one, and nothing is uploaded anywhere.

use recorder_core::share::Cut;
use recorder_core::share::link::{COPIED, COPY, GOOD_FOR, Link, NOTE, READY, UPLOAD};
use recorder_core::site_browser::sites::streamable;

use super::*;
use crate::share::link::{NOTE as NOTE_ID, SAYS, STATE, TILE, TILE_SAYS};

const VIDEO_LINK: &str = "https://streamable.com/ab12cd";
const UPLOADING: &str = "Uploading to Streamable: upload";

impl Fixture {
    /// Starts the app, opens the share panel on `video` and chooses the
    /// Temporary link tile. Streamable will show `VIDEO_LINK`.
    fn share_for_a_link(&mut self, video: &Path, cx: &mut TestAppContext) {
        self.world().link = Some(VIDEO_LINK.into());
        self.start(cx);
        cx.update(|cx| share::open(video.to_path_buf(), cx));
        cx.run_until_parked();
        click(TILE, cx);
    }

    /// The link the index holds for `cut` of `video` at `now`.
    fn kept(&self, video: &Path, cut: Cut, now: SystemTime) -> Option<Link> {
        LibraryFiles::in_folder(&self.data()).index(|index| index.link(video, cut, now))
    }
}

fn whole(seconds: u64) -> Cut {
    Cut::whole(Duration::from_secs(seconds))
}

fn clipboard(cx: &mut TestAppContext) -> Option<String> {
    cx.read_from_clipboard().and_then(|item| item.text())
}

#[gpui_kit::test]
fn the_tile_says_the_video_goes_to_streamable_and_anyone_with_the_link_can_watch(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    sites_take(Duration::from_secs(2), cx);
    f.start(cx);
    cx.update(|cx| share::open(video, cx));
    cx.run_until_parked();

    // Before anything is chosen the tile says where the video would go.
    assert_eq!(text(TILE_SAYS, cx), SAYS);
    assert!(SAYS.contains("Streamable"));
    assert!(SAYS.contains("Anyone with the link can watch"));
    assert_eq!(text(POST, cx), CHOOSE_WHERE);

    click(TILE, cx);

    assert_eq!(text(POST, cx), UPLOAD);
    assert_eq!(text(NOTE_ID, cx), NOTE);
    // A link has no caption.
    assert!(!is_shown(CAPTION, cx));
    // The part is as long as a guest may upload, ending at the video's end.
    assert_eq!(text(share::CUT, cx), "0:02.0 to 0:04.0 (2.0 s)");
    // Nothing went anywhere yet.
    assert!(f.world().opened.is_empty());
}

#[gpui_kit::test]
fn the_video_is_uploaded_through_streamables_page_and_the_link_is_copied(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_for_a_link(&video, cx);
    f.world().uploading = true;

    click(POST, cx);
    until_line(IN_PANEL, UPLOADING, cx);

    {
        let world = f.world();
        // Streamable's own page, as a guest: nothing in the address.
        assert_eq!(world.went_to, ["https://streamable.com/"]);
        // A video a guest may upload as it is is not copied.
        assert_eq!(world.attached, std::slice::from_ref(&video));
        // The window stays out of sight: nothing needs the user.
        assert_eq!(world.opened, [(None, Placement::OffScreen)]);
        assert!(world.placed.is_empty());
    }
    // The page shows the link while the video still goes up: not yet.
    for _ in 0..20 {
        cx.executor().advance_clock(LOOK_EVERY);
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(text(line::id(IN_PANEL, line::TEXT), cx), UPLOADING);
    assert_eq!(clipboard(cx), None);

    f.world().uploading = false;
    until_line(IN_PANEL, COPIED, cx);

    assert_eq!(clipboard(cx).as_deref(), Some(VIDEO_LINK));
    let world = f.world();
    assert_eq!(world.cache_emptied, 1);
    assert!(world.closed);
    drop(world);
    // No account and no hashtags come of a link.
    let remembered = f.remembered();
    assert!(remembered.accounts.is_empty());
    assert_eq!(remembered.hashtags, "#gaming");
}

#[gpui_kit::test]
fn the_part_is_prepared_to_what_a_guest_may_upload(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put("Deadlock/a match.mp4", &TestVideo::new(TestCodec::Hevc));
    sites_take(Duration::from_secs(1), cx);
    f.share_for_a_link(&video, cx);

    click(POST, cx);
    until_line(IN_PANEL, COPIED, cx);

    let attached = f.world().attached.clone();
    assert_eq!(attached.len(), 1);
    let copy = &attached[0];
    // The copy is not the user's: it is kept with the copies for sites.
    assert_eq!(copy.parent(), Some(f.data().join("posting").as_path()));
    let name = copy.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.ends_with(" streamable.mp4"), "{name}");
    let facts = recorder_media::open(copy).unwrap().facts().clone();
    let length = facts.length.as_secs_f64();
    assert!((0.5..=1.6).contains(&length), "{length}");
    assert_eq!(facts.picture.unwrap().codec, Codec::H264);
    assert!(!f.folder().join("Shared").exists());
}

#[test]
fn a_guest_may_upload_250_mb_10_minutes_and_1080p() {
    let limits = streamable::LIMITS;
    assert_eq!(limits.largest, 250 * 1024 * 1024);
    assert_eq!(limits.longest, Duration::from_secs(10 * 60));
    assert_eq!(limits.short_side, 1080);
}

#[gpui_kit::test]
fn with_the_panel_closed_the_link_is_not_copied_and_the_status_line_offers_to(
    cx: &mut TestAppContext,
) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_for_a_link(&video, cx);
    f.world().uploading = true;
    click(POST, cx);
    until_line(IN_PANEL, UPLOADING, cx);

    click(share::CLOSE, cx);
    assert!(!is_shown(share::PANEL, cx));
    f.world().uploading = false;
    until_line(MAIN, READY, cx);

    assert_eq!(clipboard(cx), None);
    assert_eq!(text(line::id(MAIN, line::COPY_LINK), cx), COPY);
    click(line::id(MAIN, line::COPY_LINK), cx);
    assert_eq!(clipboard(cx).as_deref(), Some(VIDEO_LINK));
    assert_eq!(text(line::id(MAIN, line::TEXT), cx), COPIED);
}

#[gpui_kit::test]
fn a_link_is_remembered_for_two_days_and_offered_for_the_same_part(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 4);
    f.share_for_a_link(&video, cx);
    click(POST, cx);
    until_line(IN_PANEL, COPIED, cx);

    // Kept with its expiry: two days from now.
    let now = SystemTime::now();
    let hour = Duration::from_secs(3600);
    let kept = f.kept(&video, whole(4), now).expect("the link is kept");
    assert_eq!(kept.address, VIDEO_LINK);
    assert!(kept.expires > now + GOOD_FOR - hour && kept.expires <= now + GOOD_FOR);
    assert_eq!(f.kept(&video, whole(4), now + GOOD_FOR + hour), None);

    // The same part again: the link is offered, and nothing is uploaded.
    click(line::id(IN_PANEL, line::CLOSE), cx);
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("something else".into()));
    cx.update(|cx| share::open(video.clone(), cx));
    cx.run_until_parked();
    click(TILE, cx);
    assert_eq!(text(POST, cx), COPY);
    assert_eq!(
        text(NOTE_ID, cx),
        "This part already has a link. It works for 1 day 23 hours more."
    );
    click(POST, cx);
    assert_eq!(clipboard(cx).as_deref(), Some(VIDEO_LINK));
    assert_eq!(
        text(STATE, cx),
        "Link copied. It works for 1 day 23 hours more."
    );
    assert_eq!(f.world().went_to.len(), 1, "nothing was uploaded again");
    assert!(!is_shown(line::id(IN_PANEL, line::TEXT), cx));

    // Another part of the video has no link.
    let from = in_window(cx, |window, _| {
        window.find(share::END_HANDLE).bounds().center()
    });
    let to = in_window(cx, |window, _| {
        let strip = window.find(share::STRIP).bounds();
        point(
            strip.origin.x + strip.size.width * 0.5,
            strip.origin.y + strip.size.height / 2.,
        )
    });
    in_window(cx, |window, cx| window.drag(from, to, cx));
    assert_eq!(text(share::CUT, cx), "0:00.0 to 0:02.0 (2.0 s)");
    assert_eq!(text(POST, cx), UPLOAD);
    assert_eq!(text(NOTE_ID, cx), NOTE);
}

#[gpui_kit::test]
fn a_link_that_ran_out_is_not_offered(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    let three_days_ago = SystemTime::now() - Duration::from_secs(3 * 24 * 3600);
    let old = Link::made(VIDEO_LINK.into(), three_days_ago);
    LibraryFiles::in_folder(&f.data())
        .index(|index| index.keep_link(&video, whole(2), &old, three_days_ago));

    f.share_for_a_link(&video, cx);

    assert_eq!(text(POST, cx), UPLOAD);
    assert_eq!(text(NOTE_ID, cx), NOTE);
}

#[gpui_kit::test]
fn what_streamable_shows_counts_only_if_it_is_a_videos_link(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_for_a_link(&video, cx);
    f.world().link = Some("https://streamable.com/signup?signup_src=guest-banner".into());

    click(POST, cx);
    until_line(
        IN_PANEL,
        "No link was made: Streamable never showed one.",
        cx,
    );

    assert_eq!(clipboard(cx), None);
    assert_eq!(f.kept(&video, whole(2), SystemTime::now()), None);
    assert!(!is_shown(line::id(IN_PANEL, line::COPY_LINK), cx));
}

#[gpui_kit::test]
fn cancel_stops_the_upload_and_no_link_is_kept(cx: &mut TestAppContext) {
    let mut f = Fixture::new();
    let video = f.put_video("Deadlock/a.mp4", 2);
    f.share_for_a_link(&video, cx);
    f.world().uploading = true;
    click(POST, cx);
    until_line(IN_PANEL, UPLOADING, cx);

    click(line::id(IN_PANEL, line::CANCEL), cx);
    until_line(IN_PANEL, "The link was cancelled.", cx);

    assert_eq!(clipboard(cx), None);
    assert_eq!(f.kept(&video, whole(2), SystemTime::now()), None);
    assert_eq!(text(POST, cx), UPLOAD);
}

#[test]
fn streamables_real_step_list_is_what_the_page_of_these_tests_answers() {
    let post = recorder_core::site_browser::sites::Post {
        file: Path::new("a.mp4"),
        caption: "",
    };
    let steps = format!("{:?}", (streamable::STREAMABLE.steps)(&post));
    for mark in ["https://streamable.com/", "video-url", "Uploading..."] {
        assert!(steps.contains(mark), "{mark}");
    }
}

// Send to phone's way out: a link and its QR code.

mod for_phone {
    use std::net::{IpAddr, Ipv4Addr};

    use recorder_core::share::link::FOR_PHONE;
    use recorder_core::share::phone::NO_NETWORK;

    use super::*;
    use crate::share::phone::link::{LINK_ADDRESS, LINK_QR, OFFER, SCAN};
    use crate::share::phone::{self, Hidden, Network, Sending};

    /// Opens the card that sends `files` to a phone.
    fn send(files: &[&Path], cx: &mut TestAppContext) {
        let files = files.iter().map(|file| Sending::whole(file)).collect();
        cx.update(|cx| phone::open(files, cx));
        cx.run_until_parked();
    }

    fn on_the_home_network(cx: &mut TestAppContext) {
        let address = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
        cx.update(|cx| cx.set_global(Network(Rc::new(move || address))));
    }

    fn hidden_from_capture(cx: &mut TestAppContext) -> bool {
        is_shown(phone::CARD, cx);
        cx.update(|cx| cx.try_global::<Hidden>().is_some_and(|hidden| hidden.0))
    }

    #[gpui_kit::test]
    fn when_the_phones_page_did_not_open_the_card_makes_a_link_and_shows_its_code(
        cx: &mut TestAppContext,
    ) {
        let mut f = Fixture::new();
        let video = f.put_video("Deadlock/a.mp4", 2);
        f.world().link = Some(VIDEO_LINK.into());
        f.world().uploading = true;
        on_the_home_network(cx);
        f.start(cx);
        send(&[&video], cx);
        until("showed the phone's code", cx, |cx| is_shown(phone::QR, cx));

        // The way out is offered while no phone has opened the page.
        assert_eq!(text(OFFER, cx), FOR_PHONE);
        click(OFFER, cx);

        // The phone's own code is gone, and the video goes to Streamable.
        assert!(!is_shown(phone::QR, cx));
        until("said it uploads", cx, |cx| {
            text(phone::STATE, cx) == UPLOADING
        });
        assert!(!is_shown(LINK_QR, cx));
        assert!(!is_shown(OFFER, cx));
        assert_eq!(f.world().attached, std::slice::from_ref(&video));

        f.world().uploading = false;
        until("showed the link's code", cx, |cx| is_shown(LINK_QR, cx));

        assert_eq!(text(LINK_ADDRESS, cx), VIDEO_LINK);
        assert_eq!(text(phone::STATE, cx), SCAN);
        // The window is out of screen captures while the link's code shows.
        assert!(hidden_from_capture(cx));
        // The link is for the phone: it is not put on the clipboard, and
        // the status line offers to.
        assert_eq!(clipboard(cx), None);
        assert_eq!(text(line::id(MAIN, line::TEXT), cx), READY);
        assert!(f.kept(&video, whole(2), SystemTime::now()).is_some());

        click(phone::CLOSE, cx);
        assert!(!is_shown(phone::CARD, cx));
        assert!(!hidden_from_capture(cx));
    }

    #[gpui_kit::test]
    fn a_part_that_has_a_link_shows_its_code_at_once_even_without_a_network(
        cx: &mut TestAppContext,
    ) {
        let mut f = Fixture::new();
        let video = f.put_video("Deadlock/a.mp4", 2);
        let now = SystemTime::now();
        let link = Link::made(VIDEO_LINK.into(), now);
        LibraryFiles::in_folder(&f.data())
            .index(|index| index.keep_link(&video, whole(2), &link, now));
        f.start(cx);
        send(&[&video], cx);
        assert_eq!(text(phone::STATE, cx), NO_NETWORK);

        click(OFFER, cx);

        assert!(is_shown(LINK_QR, cx));
        assert_eq!(text(LINK_ADDRESS, cx), VIDEO_LINK);
        assert!(f.world().opened.is_empty(), "nothing was uploaded");
    }

    #[gpui_kit::test]
    fn a_link_is_offered_for_one_video_only(cx: &mut TestAppContext) {
        let mut f = Fixture::new();
        let video = f.put_video("Deadlock/a.mp4", 2);
        let other = f.put_video("Deadlock/b.mp4", 2);
        let picture = f.folder().join("Deadlock").join("c.png");
        fs::write(&picture, b"a picture").unwrap();
        on_the_home_network(cx);
        f.start(cx);

        send(&[&video, &other], cx);
        until("showed the phone's code", cx, |cx| is_shown(phone::QR, cx));
        assert!(!is_shown(OFFER, cx));

        send(&[&picture], cx);
        until("showed the phone's code", cx, |cx| is_shown(phone::QR, cx));
        assert!(!is_shown(OFFER, cx));
    }

    #[gpui_kit::test]
    fn an_upload_that_fails_says_so_on_the_card(cx: &mut TestAppContext) {
        let mut f = Fixture::new();
        let video = f.put_video("Deadlock/a.mp4", 2);
        f.world().link = Some("https://streamable.com/login".into());
        f.start(cx);
        send(&[&video], cx);

        click(OFFER, cx);

        until("said why", cx, |cx| {
            text(phone::STATE, cx) == "No link was made: Streamable never showed one."
        });
        assert!(!is_shown(LINK_QR, cx));
    }
}
