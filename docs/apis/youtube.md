# YouTube

What the project relies on from YouTube's own pages, and from Google's sign-in, to post a video there (ADR 0006). No API, key or OAuth is used: the app drives the page a person would use, in a site window (`docs/apis/webview2.md`).

Read on 2026-12-11 from YouTube's help pages ("Upload YouTube videos", "Upload videos longer than 15 minutes"), from Google's help page "Sign in with a supported browser", and from the sharing reference of spec #21 (how Kairos 1.2.4 posts). **None of it has run against the real site**: agents work on macOS, where a site window cannot be driven, and no test may reach YouTube or sign in to an account. The selectors and addresses below are what Studio's pages were known to use; none is documented by YouTube. Ticket #59 checks them on a real PC with a real account; when one is wrong, it is a change to the constants at the top of `crates/core/src/site_browser/sites/youtube.rs` (or, for Google's refusal, of `crates/core/src/site_browser/signs.rs`) and to this page.

## Where the code is

- `crates/core/src/site_browser/sites/youtube.rs`: YouTube's entry in the list of sites, its limits, the title rule, its step list, and a page that mimics Studio's upload dialog for the test.
- `crates/core/src/site_browser/signs.rs` and `driver.rs`: how Google's refusal to sign in is known, and that it ends the post.
- `crates/app/src/posting/`: the post as it runs, and the hand to the user's own browser.

## What YouTube takes

| Limit           | Value                      | From                                                     |
| --------------- | -------------------------- | -------------------------------------------------------- |
| Longest video   | 15 minutes                 | YouTube's help, "Upload videos longer than 15 minutes"   |
| Largest file    | 256 GB                     | The same page                                            |
| Picture         | 2160 on the short side     | The sharing reference                                    |
| Frames a second | 60                         | The sharing reference                                    |
| Format          | MP4, H.264 with AAC        | The sharing reference's recipe                           |
| Title           | 100 characters, no `<` `>` | The sharing reference; Studio counts and refuses as said |
| Screenshots     | Not taken                  | The sharing reference                                    |

- Fifteen minutes is the limit of an account that has not been verified by phone. A verified account may upload 12 hours; the app does not ask which kind it is, so every post is cut to 15 minutes.
- No copy is ever near 256 GB. The number is there because a site's limits name a largest file.
- A video narrower than it is tall (9:16) is a Short for YouTube and may be 3 minutes long, and the sharing reference adds `#Shorts` to its title. The app does not make 9:16 copies yet (#67), so neither rule is here.
- Sites are offered in the share panel, which opens for a video. A screenshot has no share panel, so YouTube is not offered for one.

## The title

`youtube::title` makes it from the caption: every `<` and `>` taken out, line ends and runs of spaces made one space, and cut to 100. YouTube counts UTF-16 units (an emoji is two), so the cut does too and never splits a character. A caption with nothing in it types nothing, and YouTube's own title stays: the file's name.

The description, the audience ("made for kids" or not) and the visibility are the user's, in YouTube's window.

## The page flow

| Step                 | What the app does                                                                                | What it relies on                                                                                   |
| -------------------- | ------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------- |
| open the upload page | Goes to `https://www.youtube.com/upload`                                                         | YouTube sends it on to `studio.youtube.com/channel/<id>/videos/upload`, with the upload dialog open |
| upload page          | Waits up to 60 seconds for `ytcp-uploads-file-picker`                                            | The part of the upload dialog with "Select files"                                                   |
| attach the video     | Attaches the file to `ytcp-uploads-file-picker input[type="file"]` (or `input[name="Filedata"]`) | The dialog's own file input, hidden behind its button                                               |
| details              | Waits up to 60 seconds for `#title-textarea #textbox`                                            | The title's box in the details, which show once a file is chosen                                    |
| title                | Clicks that box, selects what is in it and types the title key by key                            | YouTube fills the box with the file's name; text set by script is ignored                           |
| press Publish        | Shows the window and waits up to 30 minutes for `ytcp-video-share-dialog a#share-url`            | The dialog Studio shows once the video is published; its link is the video's                        |

- **Studio's host is the site's.** The site's host is `youtube.com`, so `studio.youtube.com` counts as the site and the file may be attached there (`Site::allows_attach`).
- **The user finishes.** No step clicks anything but the title's box. The window comes up as soon as the title is written, while the video still uploads, and the user sets the audience and the visibility and presses Publish. The status line says so.
- **A post counts only on Studio's own dialog.** The upload dialog shows the video's link from the start, before anything is published; only the link inside `ytcp-video-share-dialog` counts. An upload dialog closed by hand leaves a draft, which is not a post. Without the dialog the wait runs out and the post is handed over; after a hand-over the app goes on waiting for the same dialog, and says "Not posted" if it never comes.
- **Studio shows that dialog for a video saved as private or unlisted, and for one scheduled, too.** Each is what the user chose, so each counts.
- **The link** in the dialog is offered to the user (Open, Copy link). It is never logged and never saved.
- An account without a channel is asked to make one first, and a channel may be over its daily number of uploads. Either way the details never show, and the post is handed over with the window up.

## Signing in

- YouTube signs in through Google. A signed-out visitor to the upload page is sent to `accounts.google.com`; the driver knows a sign-in page by that host (`signs.rs`), shows the window, and starts the post over once the user is through.
- The accounts page's Sign in opens `https://studio.youtube.com/` in YouTube's site window, on screen. Studio is only for the signed in, so it leads to Google's sign-in and back.
- **Signed in means the cookie `LOGIN_INFO` exists** for `https://youtube.com/`. Only cookie names are looked at (`site_browser/session.rs`). The window closes itself when the cookie is there.
- **Where the sign-in lives:** only in YouTube's profile folder, `<data folder>/sites/youtube`, as the browser's own cookies; it is a sign-in to the Google account, for that folder alone. The app keeps one word beside it in `<data folder>/posting.json`. No password, cookie value or account name is ever read, saved or logged.
- **Signing out** closes YouTube's window and deletes the profile folder, as for every site.

## When Google refuses the sign-in

Google may refuse to sign in inside an app's own browser. In place of the next step of its sign-in it shows "Couldn't sign you in. This browser or app may not be secure." Whether it does depends on the account and on what Google makes of WebView2 that day; the app cannot know beforehand.

The refusal is known (`signs::is_refused`, and the driver's wait for a sign-in) by either of:

- the page being on `accounts.google.com` with `rejected` in its path (`/v3/signin/rejected`, and `/signin/v2/deniedsigninrejected` before it);
- a page on `accounts.google.com` showing the text "This browser or app may not be secure".

The same words on any other host mean nothing.

**During a post**, the driver ends with `Outcome::SignInRefused` at once: no waiting gets past that page. The app then, without being asked:

1. puts the prepared file on the clipboard (the copy made for YouTube, or the video itself when it needed none);
2. opens `https://www.youtube.com/upload` in the user's own browser;
3. shows the file in its folder;
4. closes YouTube's site window.

The status line says what happened and keeps the handle that drags the file out, Show in folder and Open in my browser. The post is over for the app: what the user does in their browser it cannot see, so nothing is counted as posted and no link is offered. The copy is deleted three days later, as every copy made for a site.

**On the accounts page**, the sign-in window closes and the page says that Google does not let the user sign in inside the app, and that a post to YouTube opens in their own browser all the same. The row stays "Not connected".

The app does not remember a refusal. The next post tries the site window again, since Google may let another account or another day through; the user who is always refused meets Google's sign-in first each time, and is handed to their browser when it refuses.

## After a post

As for X (`docs/apis/x.md`): the cache is emptied, the window is closed except after a hand-over that was never confirmed, and the copy is deleted after three days.

## Never verified

- Every selector and address in the table, and that `youtube.com/upload` still leads to Studio's upload dialog.
- That Studio's file input accepts a file given by `DOM.setFileInputFiles`, and that the title's box takes keyboard input as typed (select all, then keys).
- That the share dialog is `ytcp-video-share-dialog` with the link in `a#share-url`, and that Studio shows it only once the video is published, saved or scheduled. If the user presses Publish while the video still uploads, Studio is thought to show another dialog first ("still uploading"); the app would then go on waiting, with the window up.
- That `LOGIN_INFO` is the session cookie's name on `youtube.com`.
- The address and the words of Google's refusal, and whether WebView2 is refused at all on the owner's PC.
- That a file on the clipboard can be pasted into Studio's upload dialog in the user's browser; dragging it from the folder that is shown is the way known to work.
