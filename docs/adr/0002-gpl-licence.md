# The app is licensed GPL-3.0-or-later

The built-in recorder links libobs (GPL-2.0-or-later) through Rust bindings that are GPL-3.0, and the library, editor, sharing and built-in recorder are modelled on Kairos (GPL-2.0-or-later), whose logic may be ported. We license the whole app GPL-3.0-or-later, because one licence for everything is simpler than fencing the GPL parts off behind a process boundary and keeping the rest permissive.

## Consequences

- Every release must offer its complete source, and the notices file (`THIRD-PARTY-NOTICES.md`) credits what the app builds on.
- A dependency whose licence GPL-3.0 cannot be combined with cannot be linked into the app.
- From Kairos only source and behaviour are taken. Its name, logo, artwork, sounds and translations are not.
