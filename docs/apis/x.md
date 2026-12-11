# X

What the project relies on from X's own pages to post a video there (ADR 0006). No API, key or OAuth is used: the app drives the page a person would use, in a site window (`docs/apis/webview2.md`).

Read on 2026-12-11 from X's help centre and its documentation for websites, and from the sharing reference of spec #21 (how Kairos 1.2.4 posts). **None of it has run against the real site**: agents work on macOS, where a site window cannot be driven, and no test may reach X. The selectors below are the reference's starting point. Ticket #59 checks them on a real PC with a real account; when one is wrong, it is a change to the constants at the top of `crates/core/src/site_browser/sites/x.rs` and to this page.

## Where the code is

- `crates/core/src/site_browser/sites/x.rs`: X's entry in the list of sites, its limits, its step list, and a page that mimics its composer for the test.
- `crates/core/src/posting/`: the caption, the copy made for a site, the account states.
- `crates/app/src/posting/`: the post as it runs, the status line, the seam to the site window.

## What X takes

| Limit            | Value                  | From                                                                 |
| ---------------- | ---------------------- | -------------------------------------------------------------------- |
| Longest video    | 140 seconds            | X's help centre, "How to share and watch videos on X"                |
| Largest file     | 512 MB                 | The same page                                                        |
| Picture          | 1080 on the short side | The sharing reference                                                |
| Frames a second  | 60                     | The sharing reference                                                |
| Format           | MP4, H.264 with AAC    | The sharing reference's recipe                                       |
| Caption          | 280 characters         | X's documentation for websites                                       |

These are the limits of an account without Premium. A Premium account may post hours and gigabytes; the app does not ask which kind of account it is, so every post is cut to 140 seconds. Offering the longer limit is a later ticket's.

The app does not count the caption's characters. X's composer shows when a caption is too long and keeps its Post button off, and the user shortens it there.

## The page flow

| Step              | What the app does                                                              | What it relies on                                                                 |
| ----------------- | ------------------------------------------------------------------------------ | --------------------------------------------------------------------------------- |
| open the composer | Goes to `https://x.com/intent/tweet?text=<caption>`                            | X's documented web intent. `text` is the caption, URL-encoded UTF-8               |
| composer          | Waits for `[data-testid="tweetTextarea_0"]`                                    | The composer's text box                                                           |
| attach the video  | Attaches the file to `input[data-testid="fileInput"]`                          | The composer's own file input, hidden behind its media button                     |
| video attached    | Waits for `[data-testid="attachments"]`                                        | The video's preview in the composer                                               |
| upload            | Waits up to 15 minutes for `[data-testid="tweetButton"]` to stop being disabled | X sets `aria-disabled="true"` on the Post button while the video uploads          |
| press Post        | Shows the window and waits up to 30 minutes for `[data-testid="toast"] a[href*="/status/"]` | X's "Your post was sent" notice, whose View link is the post's address |

- **The caption comes in the address.** Nothing is typed into X's page, so the rule that the sites' editors ignore text set by script does not come into it. The sharing reference names `x.com/intent/post`; `intent/tweet` is the address X documents, and the one used. The address holds the caption, so it is never logged.
- **The Post button is live as soon as there is text**, before any video. That is why "video attached" comes before "upload": the button says nothing until the video is in the composer.
- **The user presses Post.** No step clicks in X's page. The app's part ends with the video uploaded and the window in front of the user.
- **A post counts only on X's own notice.** A composer that closes without it may be a post thrown away. Without the notice the wait runs out and the post is handed over; after a hand-over the app goes on waiting for the same notice, and says "Not posted" if it never comes.
- **The link** in the notice is offered to the user (Open, Copy link). It is never logged and never saved.

## Signing in

- A signed-out visitor to the composer is sent to `https://x.com/i/flow/login`. The driver knows a sign-in page by `login` in the address's path (`signs.rs`), shows the window, and starts the post over once the user is through.
- The accounts page's Sign in opens the same address in X's site window, on screen.
- **Signed in means the cookie `auth_token` exists** for `https://x.com/`. The app asks the browser for the cookies of that address (`Network.getCookies`) and looks only at their names (`site_browser/session.rs`). The window closes itself when the cookie is there.
- **Where the sign-in lives:** only in X's profile folder, `<data folder>/sites/x`, as the browser's own cookies. The app keeps one word beside it, in `<data folder>/posting.json`: that X was connected, or that it has since asked to sign in again. No password, cookie value or account name is ever read, saved or logged.
- **Signing out** closes X's window and deletes the profile folder. WebView2 lets go of the folder a moment after its window closes, so the delete is tried for ten seconds.
- A sign-in that opens a second window ("Sign in with Google" or "with Apple") is refused by the lockdown. Signing in with a name and password, and a passkey or code after it, stay in the one page.

## After a post

- The browser's cache is emptied with `Network.clearBrowserCache` when the driver ends, however the post ended. Cookies are not in the cache. The cache is also capped at 64 MB by a browser argument (`windows.rs`).
- X's window is closed, except after a hand-over that was never confirmed, where the user may still be in it.
- The copy made for X is in `<data folder>/posting` and is deleted three days later, when the app starts or a post ends.

## Never verified

- Every selector and address in the table, and that `aria-disabled` is how the Post button is off during an upload.
- That X's page accepts a file given to its input by `DOM.setFileInputFiles`.
- That `auth_token` is still the session cookie's name, and that `Network.getCookies` and `Network.clearBrowserCache` work through WebView2's `CallDevToolsProtocolMethod`.
- That a captcha on X is caught by the driver's captcha rule (an Arkose frame).
- That the profile folder can be deleted within ten seconds of the window closing.
