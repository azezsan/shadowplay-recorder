# Posting goes through the sites' own pages

To post a video to X, TikTok, Instagram or YouTube, the app drives each site's own upload page in a webview window, as Kairos does. The user signs in on the site's page, so the app never sees or stores a password. No official API is used: each needs a registered and reviewed app with its own keys, which an open-source desktop app installed by strangers cannot offer or keep secret.

## Consequences

- A site changing its upload page breaks posting to it until an update ships. A step that cannot finish hands over to the user with the prepared file ready to drag in, and that hand-over is the safety net.
- Each site has its own browser profile folder in the app's data folder. Signing out of a site deletes its folder.
- A site's steps are data, so a changed page is a data fix.
- Tests run a site's steps against a local page that mimics its upload flow. Posting to the real sites is checked by the owner by hand.
