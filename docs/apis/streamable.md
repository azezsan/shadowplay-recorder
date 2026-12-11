# Streamable

What the project relies on from Streamable's own page to make a temporary link (ADR 0006). No API, key, OAuth or account is used: the app gives the video to the page a guest would use, in a site window (`docs/apis/webview2.md`).

Read on 2026-12-11 from the script Streamable's public page loads (`https://streamable.com/`, `main.0c75cd58.js`), which was fetched and read, not run, and from the sharing reference of spec #21 (how Kairos 1.2.4 makes its link). **None of it has run against the real site, and nothing was ever uploaded to it**: agents work on macOS, where a site window cannot be driven, and no test may reach Streamable. Ticket #59 checks it on a real PC; when something is wrong, it is a change to the constants at the top of `crates/core/src/site_browser/sites/streamable.rs` and to this page.

## Where the code is

- `crates/core/src/site_browser/sites/streamable.rs`: what a guest may upload, the step list, and a page that mimics Streamable's for the test. Streamable is written as a site, and is not in the list of sites: it has no account, no caption and no row on the accounts page.
- `crates/core/src/share/link.rs`: the check a link must pass, the two days, the words.
- `crates/core/src/library/index/links.rs`: the links the library's index remembers.
- `crates/app/src/posting/link.rs`: the upload as it runs, and what becomes of the link.
- `crates/app/src/share/link.rs` and `crates/app/src/share/phone/link.rs`: the tile in the share panel, and the phone card's way out.

## What a guest may upload

| Limit           | Value                  | From                                                                     |
| --------------- | ---------------------- | ------------------------------------------------------------------------ |
| Longest video   | 10 minutes             | The page's script: "free for videos up to 10 min or 250 MB"              |
| Largest file    | 250 MB                 | The same                                                                 |
| Picture         | 1080 on the short side | The sharing reference                                                    |
| Frames a second | 60                     | The sharing reference                                                    |
| Format          | MP4, H.264 with AAC    | The sharing reference's recipe; Streamable takes more, this always plays |
| Kept for        | 2 days                 | The page's banner for a guest: "Videos expire after 2 days."             |

The part is prepared as a copy for a site is (`posting::copy::plan` with these limits): a video that is already all of this goes up as it is, anything else is re-encoded first. The copy is kept in `<data folder>/posting` and deleted three days later.

## The page flow

| Step             | What the app does                                                                                       | What it relies on                                                                                                 |
| ---------------- | ------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- |
| open the page    | Goes to `https://streamable.com/`                                                                       | A visitor who is not signed in is a guest and may upload                                                          |
| attach the video | Attaches the file to the first `input[type="file"]`                                                     | The page's hidden file input; giving it a file starts the upload, with no button to press                         |
| upload started   | Waits up to 60 seconds for `a#video-url-input` (or `.video-url a[href]`)                                | The page shows the video's link, beside "Copy Link", as soon as the upload starts                                 |
| upload           | Waits up to 15 minutes until the page shows none of "Upload queued", "Uploading...", "Still working..." | The words the page puts over a video that is not all there yet. "Processing..." comes after and is not waited for |
| read the link    | Reads the address of the same link element                                                              | Its `href` is `https://streamable.com/<id>`                                                                       |

- **Nothing is typed or pressed** in Streamable's page, and its window never comes up by itself, except for a captcha or a sign-in page, which the driver knows as on any site.
- **The link counts only if it is a video's**: exactly `https://streamable.com/<id>`, the id letters and digits, and not one of Streamable's own pages (`share::link::address`). Anything else the page showed is never copied, shown or kept, and the upload ends as "No link was made".
- **The link shows before the upload is done**, which is why the step list waits for the page's "Uploading..." to go before it reads it. A link pasted earlier would lead to a video that is not there.
- **After a hand-over** (a required step ran out of time) the user gives the video to the page themselves; the app goes on waiting for the link with the upload done.
- **Two days are counted by the app**, from the moment it read the link. Streamable does not say when a guest's video goes, beyond its banner.

## What is kept, and where

- **The link** is kept in the library's index (`library.db` in the app's data folder, table `links`) with the video's path, the part, the video's size and modified time, and when it expires. The same part of the same, unchanged video is offered its link again instead of a new upload. A renamed video keeps its link. Expired links are deleted when the next one is kept.
- The link is **never logged** and is not in the settings or the report: whoever has it can watch the video. A log line names `streamable`, the step and the outcome.
- **No account, password, key or token exists** for a guest. What Streamable's page keeps of its guest is in its profile folder, `<data folder>/sites/streamable`, as the browser's own cookies; the app never reads them. "Sign out of all accounts" deletes that folder too.
- The browser's cache is emptied after an upload, as after a post.

## Who can watch

Anyone who has the link, with no sign-in, until Streamable deletes the video. The tile says so before anything is uploaded, and the phone card says so under its offer. A guest cannot delete the video early: the app has no way to take a link back.

## Never verified

- Every selector and word in the table, on the page as a guest's browser shows it today.
- That a guest's upload still needs no sign-in and no captcha, and that the page accepts a file given to its input by `DOM.setFileInputFiles`.
- That the link element is there before the upload ends, and that its address is the video's and not a dashboard's.
- That Streamable takes a guest's video of up to 250 MB and 10 minutes, and keeps it for two days.
- That the link, pasted into Discord, plays there.
