# TikTok

What the project relies on from TikTok's own pages to post a video there (ADR 0006). No API, key or OAuth is used: the app drives the page a person would use, in a site window (`docs/apis/webview2.md`). `docs/apis/x.md` is the same page for X; what the two share (the profile folder, the cache, the copy's clean-up) is described there and not repeated here.

Read on 2026-12-11 from the sharing reference of spec #21 (how Kairos 1.2.4 posts) and from the selector list of the open-source `tiktok-uploader` project (`wkaisertexas/tiktok-uploader`, `src/tiktok_uploader/config.toml`), which drives the same page. **None of it has run against the real site**: agents work on macOS, where a site window cannot be driven, and no test may reach TikTok. Everything below is a starting point. Ticket #59 checks it on a real PC with a real account; when something is wrong, it is a change to the constants at the top of `crates/core/src/site_browser/sites/tiktok.rs` and to this page.

## Where the code is

- `crates/core/src/site_browser/sites/tiktok.rs`: TikTok's entry in the list of sites, its limits, its step list, and a page that mimics TikTok Studio's upload page for the tests.
- `crates/app/src/posting/tests/tiktok.rs`: TikTok in the app's window, with a page of the test's own.
- Everything else is the posting every site shares (`crates/core/src/posting/`, `crates/app/src/posting/`).

## What TikTok takes

| Limit           | Value                  | From                           |
| --------------- | ---------------------- | ------------------------------ |
| Longest video   | 10 minutes             | The sharing reference          |
| Largest file    | None enforced          | The sharing reference          |
| Picture         | 2160 on the short side | The sharing reference          |
| Frames a second | 60                     | The sharing reference          |
| Format          | MP4, H.264 with AAC    | The sharing reference's recipe |

"None enforced" is written as the largest number a size can be, so a video is never re-encoded for its size alone. TikTok's own upload page states limits of its own, which differ by account and have changed over time; the app does not read them. A video TikTok refuses stops at the "upload" step and is handed over.

The app does not count the caption's characters. TikTok's editor stops taking text at its own limit.

Vertical 9:16, which the reference has on for TikTok, is ticket #67's.

## The page flow

| Step                    | What the app does                                                                                                                              | What it relies on                                                                    |
| ----------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| open the upload page    | Goes to `https://www.tiktok.com/tiktokstudio/upload`                                                                                           | TikTok Studio's upload page                                                          |
| attach the video        | Attaches the file to `input[type="file"]`, trying for up to a minute while the page loads                                                      | The file input behind "Select video". It is hidden, so nothing is waited for first   |
| video taken             | Waits for `[contenteditable="true"]`                                                                                                           | The caption editor shows once TikTok has a file                                      |
| dismiss the split offer | Presses a `button` that says "Not now", if there is one within 5 seconds. Tried twice                                                          | TikTok's offer to split a long video into parts                                      |
| dismiss the news        | Presses a `button` that says "Got it", if there is one within 5 seconds. Tried twice                                                           | TikTok's notes about new features of its editor                                      |
| caption                 | Clicks the editor, selects all and types the caption as keyboard input                                                                         | The editor is filled with the file's name, and ignores text set by script            |
| upload                  | Waits up to 15 minutes for an element whose class contains `info-status` to say "Uploaded", pressing "Not now" and "Got it" whenever one shows | The status beside the file's name: "Uploading" with a percentage, then "Uploaded"    |
| press Post              | Clicks `[data-e2e="post_video_button"]` when it is not disabled                                                                                | The Post button                                                                      |
| confirm the post        | Presses a `button` that says "Post now", if there is one within 5 seconds                                                                      | "Continue to post?", asked when TikTok has not finished checking the video           |
| posted                  | Waits up to a minute for the address to contain `/tiktokstudio/content`, or "has been uploaded"                                                | After a post TikTok goes to the account's posts, or says the video has been uploaded |

- **Nothing is the user's to press.** No step puts the window on screen. It comes up only for a sign-in, a captcha or a hand-over.
- **The Post button is live before the upload has ended** (the reference's lesson 7). The button's state says nothing, so Post is pressed only after "Uploaded" shows. If it never shows, the post is handed over at "upload" and nothing was pressed.
- **The caption is typed over the file's name.** Typing always replaces what the field holds (`cdp.rs`). A caption with a line break presses Enter there; if TikTok's hashtag suggestions are open at that moment, Enter may take the suggestion instead. Not seen, only reasoned.
- **Prompts** are dismissed by optional steps that last 5 seconds each (`Wait::Prompt`), so one that never shows costs seconds and never the post. The two before the caption run twice, because one prompt may lie over another and a press on a covered button lands on what covers it. While the upload runs, the same two are pressed whenever they show (`Step::dismissing`), at no wait of their own. A prompt that is not in this list and covers the page ends in a hand-over: the press on Post lands on the prompt and "posted" never comes.
- **Not dismissed:** TikTok's cookie banner (`tiktok-cookie-banner`). Its buttons are inside a shadow root, which a step's selector cannot reach. It lies along the bottom edge, and every element is scrolled to the middle of the page before it is pressed.
- **No link.** TikTok shows no link to the new post, so the status line offers none.
- **After a hand-over** the app waits up to 30 minutes for the same two signs, and says "Not posted" if neither comes.

## Signing in

- The accounts page's Sign in opens `https://www.tiktok.com/login/qrcode` in TikTok's site window, on screen: a QR code to scan with the TikTok app on a phone. Nothing is typed on the PC. The page links to TikTok's other ways of signing in; those that stay in the one page work, and those that open a second window (Google, Facebook, Apple) are refused by the lockdown.
- A signed-out visitor to the upload page is sent to an address under `/login`. The driver knows a sign-in page by `login` in the address's path (`signs.rs`), shows the window, and starts the post over once the user is through.
- **Signed in means the cookie `sessionid` exists** for `https://tiktok.com/`. It is set for the whole of `tiktok.com`. Only the names of the cookies are looked at (`site_browser/session.rs`). The window closes itself when the cookie is there.
- **Where the sign-in lives:** only in TikTok's profile folder, `<data folder>/sites/tiktok`. The app keeps one word beside it, in `<data folder>/posting.json`. No password, cookie value or account name is ever read, saved or logged. Signing out deletes the folder.

## A captcha

TikTok's own puzzle captcha is drawn in the page, not in a frame, as far as is known. The driver knows a captcha only as a visible frame (`cdp.rs`, `CAPTCHA_FRAMES`), so TikTok's would not bring the window up by that rule. The step it interrupts then runs out of time and the post is handed over, with the window up and the captcha in it. If #59 finds that this happens, the element to add to the rule is TikTok's captcha container.

## Never verified

- Every selector, address and label in the table. Least sure: the class `info-status` of the upload's status and its word "Uploaded"; the wording of the prompts.
- That the file input is on the upload page itself and not inside a frame. If TikTok puts the page in a frame again, as it once did, no step finds anything and the post is handed over at "attach the video".
- That TikTok's page accepts a file given to its input by `DOM.setFileInputFiles`, and typed keys from `Input.dispatchKeyEvent` in its editor.
- That `sessionid` is still the session cookie's name and that it appears as soon as the QR code is accepted.
- That the QR page works inside WebView2, and how long TikTok keeps a QR code alive.
- That being asked for en-US gives the English labels the steps look for.
- That TikTok does not refuse or hold back posts made from an embedded browser.
