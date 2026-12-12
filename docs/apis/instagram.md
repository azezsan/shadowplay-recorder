# Instagram

What the project relies on from Instagram's own pages to post a video there (ADR 0006). No API, key or OAuth is used: the app drives the page a person would use, in a site window (`docs/apis/webview2.md`). `docs/apis/x.md` has what is the same for every site: where a sign-in lives, what is logged, and what happens after a post.

Read on 2026-12-11 from Instagram's help centre ("Reels Resolution and Size") and from the sharing reference of spec #21 (how Kairos 1.2.4 posts). **None of it has run against the real site**: agents work on macOS, where a site window cannot be driven, and no test may reach Instagram or sign in to an account. The reference gives the order of the steps and says the selectors are aria-labels with fallbacks by place; it does not give the selectors themselves. The ones below are Instagram's English labels as last known to the author, so they are the likeliest part of this page to be wrong. Ticket #59 checks them on a real PC with a real account; when one is wrong, it is a change to the constants at the top of `crates/core/src/site_browser/sites/instagram.rs` and to this page.

## Where the code is

- `crates/core/src/site_browser/sites/instagram.rs`: Instagram's entry in the list of sites, its limits, its step list, and a page that mimics its "Create new post" flow for the tests.
- `crates/core/src/site_browser/steps.rs`: the step that leaves a field (`Action::LeaveField`), which Instagram is the first to need.
- `crates/core/src/posting/` and `crates/app/src/posting/`: the same as for X. The tile, the accounts row, the copy and the status line all come from the entry.

## What Instagram takes

| Limit           | Value                  | From                                                                     |
| --------------- | ---------------------- | ------------------------------------------------------------------------ |
| Longest video   | 3 minutes              | The sharing reference                                                    |
| Largest file    | none enforced          | The sharing reference                                                    |
| Picture         | 2160 on the short side | The sharing reference                                                    |
| Frames a second | 60                     | The sharing reference                                                    |
| Format          | MP4, H.264 with AAC    | The sharing reference's recipe                                           |
| Shape           | 1.91:1 to 9:16         | Instagram's help centre. A wider picture is cut at the sides by the site |

- **A video is a reel.** Instagram shares every video posted from the web as a reel.
- **Three minutes is the app's limit, not Instagram's hardest one.** The help centre lets a reel be longer, and says that one over 3 minutes is not recommended to new audiences. The app cuts to 3 minutes, as the reference does.
- **No size limit** is `u64::MAX` in the entry: a video that already plays everywhere and fits the other limits is posted as it is, whatever its size.
- The help centre asks for at least 30 frames a second and 720 pixels. The app does not make a smaller video bigger; Instagram takes it or says so on its page.
- Screenshots (8 MB in the reference) are not posted to sites yet.

## The page flow

Every label is the English one; the driver asks the site for en-US.

| Step                    | What the app does                                                                                             | What it relies on                                                                                       |
| ----------------------- | ------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------- |
| open Instagram          | Goes to `https://www.instagram.com/`                                                                          | The home page, with the bar at the side                                                                 |
| create                  | Clicks `svg[aria-label="New post"]`                                                                           | The Create entry of the side bar                                                                        |
| choose Post (optional)  | Clicks `svg[aria-label="Post"]`                                                                               | The menu Create opens. Where Create opens the dialog itself, the step is skipped                        |
| attach the video        | Attaches the file to the `input[type="file"]` in the dialog                                                   | The "Create new post" dialog's own file input, behind "Select from computer"                            |
| crop screen             | Waits for `svg[aria-label="Select crop"]`                                                                     | The crop screen's button for the list of shapes                                                         |
| reels notice (optional) | Clicks a button saying "OK" in a dialog                                                                       | "Video posts are now shared as reels", shown over the dialog for an account's first video               |
| open the crops          | Clicks `svg[aria-label="Select crop"]`                                                                        | The same button                                                                                         |
| keep the original crop  | Clicks the button saying "Original"                                                                           | A video starts as a square; "Original" keeps its own shape                                              |
| next                    | Clicks the button saying "Next"                                                                               | Crop to Edit                                                                                            |
| edit screen (optional)  | Waits for "Cover photo" in the dialog                                                                         | The Edit screen of a video                                                                              |
| next again              | Clicks the button saying "Next"                                                                               | Edit to the last screen                                                                                 |
| caption                 | Clicks `div[aria-label="Write a caption..."]` and types the caption key by key                                | The caption's field. It ignores text set by script                                                      |
| save the caption        | Takes the keyboard from the field                                                                             | **Instagram keeps the caption only when its field is left**                                             |
| caption written         | Waits for the field to show the caption's first word                                                          | The field's own text                                                                                    |
| share                   | Clicks the button saying "Share"                                                                              | The dialog's Share                                                                                      |
| shared                  | Waits up to 15 minutes for "has been shared", "Reel shared", "Post shared" or `img[alt="Animated checkmark"]` | The video uploads after Share; then Instagram says "Your reel has been shared." beside an animated tick |

- **The user presses nothing.** The window stays off screen for the whole post unless Instagram asks for a sign-in or a captcha, or a step runs out of time.
- **The caption is kept before Share.** Posts went out with an empty caption when the field was not left first (the reference's lesson 5). The list types the caption, leaves the field, looks that the field shows the caption, and only then presses Share. Each of those steps is required: if one fails the post is handed over to the user and Share is not pressed. The field is left by the browser's own blur (`document.activeElement.blur()`, which the page sees as a real one), not by a click somewhere else: no place on Instagram's page is known to be safe to click, and a click on a button that keeps the keyboard where it is would leave nothing.
- **Only the first word is looked for**, because a field shows spaces and line ends in its own way and the whole caption might not compare equal.
- **"shared" alone is not a sign of success.** The reels notice says "shared" too. The signs are the longer words and the tick.
- **A second Next waits for its screen.** A Next pressed while the screen changes may be lost. The wait is optional, so words that changed cost 20 seconds, not the post.
- **A step for something that may not be there is short.** The Post entry of Create's menu and the reels notice are there at once or not at all, so their steps wait 5 seconds (`Wait::Prompt`) and are then skipped. The reels notice is shown once per account, so most posts wait those 5 seconds for nothing. If #59 finds the notice gone for good, or finds the menu gone, the step can be deleted.
- **The original crop is required.** If the crop button is not found, the post is handed over, not shared as a square.
- **No link is captured.** Instagram does not show the new post's address. The status line says "Posted" without Open.
- **A hashtag being typed opens Instagram's list of suggestions.** The caption ends with a hashtag, so the list may be open when the field is left. Leaving the field is expected to close it. Never verified.

## Signing in

- A signed-out visitor to `https://www.instagram.com/` gets the login form, with a password field. The driver knows a sign-in page by that (`signs.rs`), shows the window, and starts the post over once the user is through.
- The accounts page's Sign in opens `https://www.instagram.com/accounts/login/` in Instagram's site window, on screen.
- **Signed in means the cookie `sessionid` exists** for `https://instagram.com/`. Only cookie names are looked at. The window closes itself when the cookie is there.
- The sign-in lives only in `<data folder>/sites/instagram`. No password, cookie value or account name is ever read, saved or logged.
- "Log in with Facebook" may open a second window, which the lockdown refuses. Signing in with a name and password, and a code after it, stay in the one page.
- After signing in Instagram may ask "Save your login info?" or to turn on notifications. Neither is answered by the app: the sign-in window closes on the cookie, and the Create entry is expected to be reachable beside them. Never verified.

## Never verified

- Every selector, label and address above, on the real site. Above all `New post`, `Post`, `Select crop`, `Write a caption...` and `Animated checkmark`.
- That Instagram's dialog accepts a file given to its input by `DOM.setFileInputFiles`.
- That a blur made by script is enough for Instagram to keep the caption, and that nothing more (a pause, another key) is needed.
- That the reels notice still exists and is closed by a button saying "OK".
- That "Cover photo" is on the Edit screen of a video.
- That `sessionid` is still the session cookie's name and is returned for `https://instagram.com/` (the pages are on `www.instagram.com`; the cookie is set for the whole domain).
- That a first-visit cookie banner (in the EU) or a prompt after signing in does not cover Create.
- That a captcha or a "suspicious login" check on Instagram is caught by the driver's rules.
- Whether Instagram cuts a picture wider than 1.91:1 at the sides even with "Original".
