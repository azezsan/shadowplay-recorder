# ShadowPlay Recorder

A Windows tray app that records each Deadlock match with NVIDIA ShadowPlay and names the video after the match.

The app is being rewritten (spec #21) into one that records any game by itself and keeps, cuts and shares the video. Words for the rewrite are defined here before code uses them. Record command, confirmed recording and the NVIDIA words go when the rewrite replaces today's app.

## Language

### Matches

**Match**:
One game of Deadlock, from its lobby being created to its lobby being destroyed, as reported by the console log.
_Avoid_: Game, round, session

**Match id**:
The number Deadlock gives a match. It is in the name of the match's recording, after the word "match". Today's app names the recording with the match id alone, and such a file is still read as a Deadlock match recording.

**Console log**:
The text file Deadlock writes when launched with `-condebug`. It is the only source of match events.
_Avoid_: Game log, debug log

**Known game**:
A game the app looks for by its process. It has a name, a process and a Steam app id, and may have a detector.

**Recognised game**:
A game the app found by itself, because the app in front showed a sign of being one: a game library's folder, a game engine's files, or Windows's own list of games. It has a name and a process, and no detector.
_Avoid_: Detected game, unknown game

**Recordable map**:
A map that means a real match. Bot, sandbox and custom maps are not recordable, and a match on one is never recorded.

**Detector**:
The piece that turns one game's own signals into match events. Deadlock's is the first. A game without a detector is recorded per play session.
_Avoid_: Profile, plugin

**Play session**:
One run of a game without a detector, from the game being in front to the game closing or a second game taking its place. Alt+Tab away and back does not end it. It gets one recording.
_Avoid_: Game session, run

**Phase**:
What the app is doing right now: idle, game running, in match, starting, recording, or finishing.
_Avoid_: State, mode

### Recording

**Recording**:
The video file the recorder writes for one match or one play session. It is kept in its game's folder and named with the game, then the time the match or play session started, then for a match the word "match" and the match id, as in `Deadlock 2026-12-10 21-03-11 match 81038409.mp4`.
_Avoid_: Capture, video

**Game's folder**:
The folder inside the recordings folder that holds one game's recordings, named after the game.
_Avoid_: Game subfolder, game directory

**Recorder**:
What captures the game and writes the recording. Today it is ShadowPlay, driven through the overlay. The rewrite replaces it with the built-in recorder.
_Avoid_: Capturer, encoder

**Built-in recorder**:
The recorder the rewrite ships inside the app, so that no other recording program is needed.

**Recorder process**:
The separate program that hosts OBS's engine for the built-in recorder. The app starts it, tells it to start and stop, and starts it again if it dies.
_Avoid_: Worker, helper, daemon

**OBS runtime**:
The files of the official OBS Studio build that ship inside the app, unmodified, for the recorder process to run on.
_Avoid_: OBS binaries, OBS install

**Stand-in recorder**:
The recorder process's engine that answers every command and records nothing. It is what runs on macOS and in tests.
_Avoid_: Mock, dummy, stub

**Game capture**:
The picture taken from inside the game by OBS's hook, in every display mode. The built-in recorder uses it for the followed game while that game's window is in front.
_Avoid_: Hook capture, injection

**Screen capture**:
The picture of the main screen. The built-in recorder uses it whenever the game capture does not have the game.
_Avoid_: Desktop capture, display capture, monitor capture

**Chosen app**:
An app the user picked to be recorded instead of the full screen. Up to five can be chosen. The one in front is recorded, or else the last one recorded while it is open.
_Avoid_: Selected app, target app, window source

**App capture**:
The picture of one chosen app's window. The built-in recorder uses it while apps are chosen, and the screen capture stands in after two seconds without a picture from it.
_Avoid_: Window capture (that is OBS's word for the source)

**Capture notice**:
The sentence that says why the screen is recorded in place of the chosen apps. It shows on the capture page and in the activity while that is so.

**Attach**:
What the game capture does to get into a game. It is tried a set number of times for each run of a game and then given up.
_Avoid_: Hook (as a verb), inject

**Sound row**:
One thing the built-in recorder records sound from: the microphone, the game, voice chat, other sounds, or an app or a recording device the player added. Each has a name, a level and a mute.
_Avoid_: Audio source, channel, input

**Sound track**:
One of the separate sounds inside a recording. Track 1 is the full mix; the first five sound rows each have a track of their own as well, named after the row.
_Avoid_: Audio stream, channel

**Full mix**:
Every sound row together, as a recording's track 1. It is what a player hears when it plays one track.
_Avoid_: Master, main track

**All-PC sound**:
Everything the PC plays, captured in one piece. It stands in as the full mix while an app's sound cannot be captured by itself, and never while a sound row of PC sound is muted.
_Avoid_: Desktop audio, system sound

**Quality level**:
One of Light, Balanced, High, Ultra and Custom: a quality value the encoder aims for and a top bitrate it never goes over.
_Avoid_: Preset, profile

**Top bitrate**:
The most bits a second a recording may use. A level's top bitrate is scaled by the picture's size, the frame rate and the codec.
_Avoid_: Max bitrate, cap

**Encoder**:
The part of the built-in recorder that turns pictures into video: one on a graphics card (NVIDIA's, AMD's, Intel's) or the processor's. Encoders are tried in that order. It is not a word for the recorder.
_Avoid_: Codec (that is H.264, HEVC or AV1, the kind of video an encoder writes)

**Attempt**:
One way to make a recording: an encoder with a picture size, a frame rate, a quality value and a top bitrate. A start lists its attempts in order and uses the first that starts.

**Left out**:
Said of an encoder that failed and is not tried for a while: 30 minutes, doubling to a day, and a week once it failed in two runs of the app.
_Avoid_: Blacklisted, disabled, banned

**Falling behind**:
Said of a recording when, for a minute, over a tenth of its pictures lagged or were skipped: the PC cannot both run the game and record it as asked.
_Avoid_: Overloaded, dropping frames, lagging

**Lighter step**:
One way a game that makes recording fall behind is recorded with less work: lighter encoder settings, then 60 frames a second, then 1080p, then 30 frames a second, then the processor's encoder. Steps are taken one at a time, for that game only, and each takes effect at the game's next recording.
_Avoid_: Downgrade, degrade, fallback (that is an encoder that did not start)

**HDR recording**:
A recording that keeps the game's brightness: HDR10, in ten bits, as HEVC or AV1. It is made only when HDR is chosen on the Quality page and the screen is in Windows HDR; any other recording is a normal one.
_Avoid_: HDR video, 10-bit recording

**Normal brightness**:
The brightness of a recording that is not an HDR recording, and what an HDR recording is brought down to wherever the app shows it.
_Avoid_: SDR, tone-mapped

**Instant replay**:
The last few minutes of play, always held while a game runs, so that a moment can be saved as a clip after it happened.
_Avoid_: Replay buffer, buffer

**Clip**:
A short video saved from instant replay or cut from a recording. A clip is not a recording.
_Avoid_: Highlight, replay

**Quick clip**:
A second, shorter save of instant replay, on a hotkey of its own: the last 30 seconds unless the player chose another length. Off until turned on.
_Avoid_: Short clip, mini clip

**Confirmation**:
The line the window shows for a few seconds after a save of instant replay: the clip's name, or why no clip was saved.
_Avoid_: Toast, popup

**Look back**:
Seeing what was just recorded while the recording goes on, in a window over the game: the recording in progress a second or two behind live, or what instant replay holds when no recording runs. An action with a hotkey of its own.
_Avoid_: Rewind, instant review, time shift

**Look-back window**:
The app's own window that look back opens over the game. It is always on top, kept out of every capture, and has the keyboard and mouse until the hotkey or Esc closes it. It cannot show over a game in exclusive full screen.
_Avoid_: Overlay, in-game overlay, popup

**Live**:
The end of what can be read of a recording in progress. The look-back window opens two seconds behind it.
_Avoid_: Real time, now

**Piece**:
One part of a recording in progress, about a second long, that the recorder writes whole before it starts the next. Everything up to the last whole piece can be played while the recording goes on.
_Avoid_: Fragment, chunk, segment

**Paced piece**:
A stretch of a file that the media crate decodes at one pace, forwards or backwards: what an edit's runs become for decoding (`recorder_media::Piece`, `render/src/pieces.rs`). Not a recording's piece.
_Avoid_: Segment, chunk

**Ring file**:
The file instant replay is kept in when it is kept on disk: one file of a fixed size, written round and round in blocks so that it always holds the last minutes, and encrypted. Often just "the ring".
_Avoid_: Buffer file, cache, temp file

**Ring's key**:
The key one ring file is encrypted with. Made fresh for each ring and kept beside it, wrapped so that only the same Windows account can unwrap it.
_Avoid_: Password, secret

**Leftover ring**:
A ring file that an earlier run left behind because it ended without a word. The next start looks at it once and removes it.
_Avoid_: Orphan, stale ring

**Recovered clip**:
A clip made at the start of the app from a leftover ring, when a game was in front shortly before the earlier run stopped. The window says "Clip recovered".
_Avoid_: Crash clip, restored clip

**Screenshot**:
A still picture of the game, taken with a hotkey or saved from one frame of a video.
_Avoid_: Capture, snapshot

**Shutter sound**:
The short click the app plays when a screenshot was taken. It is never in a recording.
_Avoid_: Camera sound, beep

**Look-back**:
Watching the recording in progress in a small window over the game, without stopping the recording.
_Avoid_: Rewind, review

**Recording by hand**:
A recording the player started with the record key or the tray. No match rule stops it: only the player does, or the recorder when the disk fills up.
_Avoid_: Manual recording, forced recording

**Mark**:
A moment in a recording that the player marked while it was being recorded, kept as how far into the video it is. Not a screenshot's mark.
_Avoid_: Bookmark, marker, tag

**Screenshot mark**:
A line drawn on a screenshot with the pen, or a shape drawn on it: an arrow, a circle or a rectangle. The code calls it `Mark` only inside a screenshot's edit (`edit/picture.rs`, `render/src/marks.rs`); anywhere else a mark is a recording's.
_Avoid_: Annotation, drawing, stroke

**Record command**:
ShadowPlay's own start or stop instruction, sent through the overlay. Never a simulated keypress.
_Avoid_: Hotkey, keypress

**Confirmed recording**:
A recording proven to have started. With ShadowPlay the proof is its file appearing in the recordings folder; with the built-in recorder it is encoded pictures going into the file. Neither the overlay's reply nor the engine's is proof.

**Start window**:
The time after a recordable map loads during which a start that has not worked is tried again: ShadowPlay's start command is re-sent, and the built-in recorder starts over with a fresh recorder process.

**Stop delay**:
How long recording continues after a match ends, to capture the post-match screen.

**Recordings folder**:
The folder that holds one folder per game, each with that game's recordings. It is the library's root, and the retention rule applies to the recordings in every game's folder. In today's app it is instead the one folder ShadowPlay is set to save a game's recordings in; the new app moves such a setting up to that folder's parent the first time it runs.

**Retention rule**:
How the app decides when to delete the oldest recordings: either the size cap or fill the disk. In a cloud folder a rule never deletes: in OneDrive and Dropbox it frees the oldest local copies, and in Google Drive it does nothing.
_Avoid_: Mode, policy

**Size cap**:
The retention rule that deletes the oldest recordings once the recordings in the recordings folder, across every game's folder, grow past a chosen total size.
_Avoid_: Quota, limit

**Fill the disk**:
The retention rule that lets recordings use the whole disk holding the recordings folder, except the free-space reserve.

**Free-space reserve**:
The free space kept on the recordings folder's disk so the next recording fits. Under fill the disk, the oldest recordings are deleted to keep it. Unless the user sets it, it follows the largest recording of any game.
_Avoid_: Headroom, buffer

### Recovery

**Notice**:
One sentence on the Status page saying what is wrong with recording right now. Several things can be wrong at once; only the most important notice shows.
_Avoid_: Alert, warning, banner, toast

**Stall**:
Ten seconds with no new encoded picture, while a recording starts or runs.
_Avoid_: Freeze, hang

**Rebuild**:
The recorder process letting go of its encoders and file writers and making new ones, without ending. It is the first answer to a stall; replacing the recorder process is the next.
_Avoid_: Reset, reinitialise

**Error state**:
What recording is in after rebuilds and a new recorder process did not end the stalls. Recording is then tried again every 5 minutes.

**Other recorder**:
Another program on the PC that records games by itself, such as ShadowPlay's Instant Replay or Game Bar's background recording. The user is told about each one once.
_Avoid_: Competing recorder, conflict

### Library

**Library**:
Every recording, clip, screenshot and export under the recordings folder, as the app lists them.
_Avoid_: Gallery, collection

**Item**:
One file of the library: a recording, a clip, a screenshot or an export.
_Avoid_: Entry, media, asset

**Index**:
The SQLite file in the app's data folder that caches what is slow to read from an item's file and holds what only the app knows about it. The folder is the truth; the index can be deleted.
_Avoid_: Database, catalogue

**Thumbnail**:
The small picture on an item's card, made by the app from the file and cached in the app's data folder.
_Avoid_: Preview, poster

**Hover preview**:
The silent, looping video a card plays in place of its thumbnail while the pointer rests on it.
_Avoid_: Preview (alone), live thumbnail

**Card**:
One item as the library page shows it: its thumbnail, title, when it was made and its size.
_Avoid_: Tile, cell

**Kept**:
The mark on a library item that stops every retention rule from deleting or counting it.
_Avoid_: Pinned, favourite, protected

**Shared copy**:
A copy of a video made to fit where it is being shared. It is cleaned up after a few days and no retention rule touches it.
_Avoid_: Upload, export

**Cloud folder**:
A recordings folder inside the folder of OneDrive, Dropbox or Google Drive. The provider's own program uploads what is in it; the app never uploads.
_Avoid_: Synced folder, backup folder

**Provider**:
OneDrive, Dropbox or Google Drive, as the owner of a cloud folder.
_Avoid_: Cloud service, sync client

**Local copy**:
The content of a file in a cloud folder, as far as it is on the PC's disk.

**Online only**:
Said of a file in a cloud folder whose content is in the cloud and not on the PC. It is listed with the thumbnail cached while it was here, and is downloaded before it is played or edited.
_Avoid_: Dehydrated, placeholder, offline

**Free up space**:
Asking the provider to make a file online only once it is uploaded. The setting of that name does it after each save. In OneDrive and Dropbox a retention rule does it to the oldest local copies in place of deleting.
_Avoid_: Dehydrate, unpin, evict

**Share panel**:
What opens over the window to share one video: its picture, the trim strip, and a tile for each place it can go. Copy is the first tile.
_Avoid_: Share dialog, share sheet

**Trim strip**:
The row of small pictures in the share panel with a handle at each end. What lies between the handles is what gets shared.
_Avoid_: Timeline, scrubber

**Copy size**:
The size a shared copy is made to fit: Original, 20 MB, 50 MB or 500 MB. A megabyte here is a million bytes, as Discord counts.
_Avoid_: Preset, quality

**Drag out**:
Dragging a card of the library, or the handle in the share panel's Copy tile, into another app, which gets the file as a copy. A video that is not H.264 at normal brightness gets a shared copy that is, made at the first drag and handed over by the next.
_Avoid_: Export, drop

**Send to phone**:
Handing videos and screenshots to a phone over the home network: the phone scans a QR code and opens a page served by the app, with no account.
_Avoid_: Phone transfer, AirDrop, cast

**Temporary link**:
A link to a part of a video uploaded to Streamable as a guest, for pasting where the file itself is too big to send. Anyone who has it can watch, and it stops working after two days. The library's index remembers it until then.
_Avoid_: Share link, upload link, cloud link

**Phone card**:
What opens over the window while files are sent to a phone: the QR code and what the phone is doing with it.
_Avoid_: QR dialog, phone panel

**Code**:
The QR code on the phone card and the one-time address it stands for. It is good for ten minutes and for the first phone that opens it.
_Avoid_: Link, token, PIN

### Playing

**Picture**:
One still image of a video, as decoded for the window.
_Avoid_: Image, still

**Sound track**:
One stream of sound inside a video file. A recording can hold several, such as the game and the microphone.
_Avoid_: Audio stream, channel

**Sound clock**:
The time of the sound being heard right now. It decides which picture is on screen: the picture follows the sound, never the other way round.
_Avoid_: Audio clock, master clock

**Player**:
The view that plays one video over the whole window, opened from a card of the library and closed back to it.
_Avoid_: Viewer, lightbox, player page

**Floating bar**:
The player's controls over the bottom of the picture: previous, play, next, time, seek, mute, volume, speed, the sound menu, save this picture and full screen. It hides while a video plays and the mouse rests.
_Avoid_: Toolbar, control strip

**Sound menu**:
The player's choice of which sound track is heard: all sounds, or one named track. It is there only for a video with several sound tracks.
_Avoid_: Audio menu, track picker

**Picture viewer**:
The view that shows one screenshot over the whole window, opened from a card of the library and closed back to it. Videos open in the player instead.
_Avoid_: Image viewer, lightbox, gallery

**Speed**:
How many times as fast as it was recorded a video plays. 1 is as recorded. The player plays a whole video at a speed; in the editor each part has its own, from a quarter to four times as fast as it was recorded, and the sound keeps its pitch.
_Avoid_: Rate, tempo, time-stretch

**Loudness**:
The player's volume and mute together, remembered between videos and between runs.
_Avoid_: Volume settings, audio level

**Readout**:
The player's own figures, off unless switched on with the I key: pictures shown, pictures dropped, processor and memory use.
_Avoid_: Stats, debug overlay, HUD

### Posting

**Site**:
A place a video is posted to by driving its own page: X, TikTok, Instagram or YouTube. A site has a name, a host and a step list.
_Avoid_: Platform, network, destination

**Site window**:
A window of the app's own that holds one site's page. It is kept off screen and comes up only when the user is needed.
_Avoid_: Browser, webview, popup

**Profile folder**:
The folder holding one site's sign-in and cache, apart from every other site's. Signing out of a site deletes it.
_Avoid_: Session, cookie jar

**Step**:
One thing the app does on a site's page, or waits for there: go to an address, wait for an element, attach the file, type, click, leave a field, wait for a sign of success.
_Avoid_: Action, command

**Step list**:
The steps that post a video to one site, in order. It is data, so a changed page is a data fix.
_Avoid_: Script, recipe, flow

**Hand-over**:
Leaving the post to the user, with the site window up, after a required step ran out of time.
_Avoid_: Fallback, manual mode

**Account**:
A site's sign-in as the accounts page shows it: connected, not connected, checking, or needing a sign-in again. The sign-in itself is in the site's profile folder; the app keeps one word about it.
_Avoid_: Login, session, credentials

**Caption**:
The text a post goes out with. Its box starts with a hashtag made from the game's name and the user's saved hashtags.
_Avoid_: Description, message

**Status line**:
The line under the main window's pages that follows the post in progress, with Cancel. The share panel shows the same line. A post everywhere has a row for each site under it.
_Avoid_: Progress bar, toast, banner

**Everywhere**:
One post of a video to X, TikTok and Instagram together, with one caption and one cut that the strictest of them takes. YouTube is not part of it.
_Avoid_: Cross-post, multi-post, all sites

**Row**:
One site's line of a post everywhere: how far the site is, and the one action that fits: Open, Show, Finish or Try again.
_Avoid_: Entry, item

### Editing

**Edit**:
The description of how a video is cut and dressed: its source, its parts in order, and what is laid over them. An edit is data, not a video file.
_Avoid_: Project, timeline

**Part**:
One unbroken stretch of the source video that an edit uses. Splitting a part makes two.
_Avoid_: Segment, clip

**Draft**:
An edit the app saved by itself for one video, offered again when that video is reopened.
_Avoid_: Autosave, project

**Cut**:
A place in an edit where one part ends and the next begins. Split makes one at the playhead.
_Avoid_: Split point, marker

**Playhead**:
The time in the edit that the editor's preview shows, and where Split cuts.
_Avoid_: Cursor, scrubber

**Footage**:
The stretches of the source video an edit keeps, in order, with parts that follow each other in the source joined. Two edits with the same footage show the same pictures.
_Avoid_: Ranges, content

**Key frame**:
A picture in a video file that can be decoded by itself. A copy without re-encoding can only begin on one.
_Avoid_: I-frame, sync point

**Zoom**:
What makes a part show one area of its picture, filling the frame. It eases in at the part's start and out at its end.
_Avoid_: Crop, magnify, punch-in

**Colours**:
How an edit makes the whole video, or one part, look: a look at a strength, and the manual sliders (brightness, contrast, saturation, warmth, tint). A part with colours of its own is shown in those in place of the video's.
_Avoid_: Grade, colour correction, filter settings

**Look**:
A ready-made set of colours with a name, applied at a strength from nothing to all of it.
_Avoid_: Filter, preset, LUT

**Area**:
The piece of the picture a zoom shows, in shares of the picture's width and height. It has the picture's shape.
_Avoid_: Region, rectangle, viewport

**Blur**:
What hides a piece of the picture for a while, so that nothing under it can be read. It stays on its footage: cutting footage away before it does not move it off what it hides.
_Avoid_: Censor, mosaic, pixelate, redaction

**Played backwards**:
A part whose footage plays from its end to its start, without sound. Only a stretch of a limited length can be.
_Avoid_: Reverse (as a noun), rewind

**Hold**:
A part that shows one picture, still and silent, for as long as it is set to: from a fifth of a second to ten.
_Avoid_: Freeze, freeze frame, still

**Ease**:
How neighbouring parts at different speeds go from one speed to the other over a moment, rather than at once, when the part is set to change smoothly.
_Avoid_: Ramp, speed ramp, blend

**Pace**:
How a part plays its footage: at its speed, backwards, or held. Two edits with the same footage at different paces last differently.
_Avoid_: Timing, mode

**Box**:
The piece of the picture a blur hides, in shares of the picture's width and height. Unlike a zoom's area it has whatever shape was dragged. The code types it `Area`, the type of a zoom's area, without the zoom's rule about its shape.
_Avoid_: Mask, region, rectangle

**Chip**:
What shows a blur, an added sound or a text on the editor's timeline, under the parts: as wide as the time it lasts. A chip is dragged by its middle to move what it shows, dragged by an edge to trim it, and clicked to choose it.
_Avoid_: Bar, clip, block, item

**Transition**:
What a cut has when it is not a jump: a fade, a fade through black, a wipe or a slide from the part that ends to the part that starts, over a length around the cut. It changes no time; the edit is as long with it as without.
_Avoid_: Effect, dissolve, crossfade

**Still**:
The one picture of a part that stands in for it during half of a transition: the first picture of the part that starts, before the cut, and the last of the part that ended, after it.
_Avoid_: Freeze frame, hold (a hold is a part made to stand still)

**Level**:
How loud one recorded sound track is in an edit, from nothing to 200%, or muted. The whole video has one for each track, and a part can have its own in their place. The full mix's level is the level of everything; once another track's level is changed, what is heard is made from the tracks themselves and the recorded full mix is left out.
_Avoid_: Volume, gain

**Fade**:
The whole edit's sound coming in from nothing at its start, or going out to nothing at its end, over up to ten seconds.
_Avoid_: Ramp, envelope

**Added sound**:
A sound file heard over an edit from a time in it, mixed with the recorded sound. It stays at that time when parts before it are removed.
_Avoid_: Music track, audio overlay

**Joined video**:
Another video put at the end of an edit with Add clip. Its parts are parts like any other, cut and removed the same way.
_Avoid_: Appended clip, second source

**Export**:
The video file written from an edit.
_Avoid_: Render, output

**Picture edit**:
The description of what is done to one screenshot: its crop, the texts laid over it, the boxes blurred, its colours and the marks drawn on it. Saving it writes a new picture beside the screenshot, named like an export; the screenshot itself is never changed.
_Avoid_: Annotation, image edit

**Crop**:
The part of a screenshot a picture edit keeps, in any shape or in 16:9, 9:16 or 1:1. Not the 9:16 frame of a video, which is its own thing.
_Avoid_: Trim, cut out

**Renderer**:
The one piece of code that draws every frame, on the graphics card: for the player, for the editor's preview and for an export.
_Avoid_: Compositor, preview renderer, export renderer

**Frame**:
One picture of an edit as the renderer draws it, at the size asked for. A picture is what a video file holds; a frame is what is shown or exported.
_Avoid_: Rendered image, output picture

**Text**:
Words laid over the video for a while, as part of an edit: with a font, a size, a colour, a style, a place and a motion in and out. It sits on its footage, so cutting footage away before it does not move it off the moment it labels.
_Avoid_: Caption (that is text made from speech), title, overlay, label

**Style**:
How a text is set off from the picture behind it: plain, on a box, with a shadow or with an outline.
_Avoid_: Effect, preset

**Motion**:
How a text arrives or leaves: at once, fading, sliding or popping. Each takes three tenths of a second.
_Avoid_: Animation, transition (that is between two parts)

**Vertical**:
An edit or a share copy made 9:16, standing upright for a phone: cropped to a 9:16 piece of the picture at a position, or the whole picture over a blurred, mirrored copy of itself that fills the frame (the blurred background). Original keeps the picture's own shape. The share panel remembers it per site.
_Avoid_: Portrait, Shorts mode, reframe

### NVIDIA

**Overlay**:
The NVIDIA App's in-game overlay, the page that holds ShadowPlay's Record button.
_Avoid_: NVIDIA App (the overlay is one part of it), GeForce Experience

**Debug port**:
The loopback port the overlay opens once its config carries the debug switch. Record commands travel over it.

**Debug switch**:
The line in the overlay's config file that opens the debug port. An NVIDIA App update can remove it.

### App

**Setup checklist**:
The conditions that must hold before a match can be recorded: Deadlock writes its console log, a recordings folder is set, and whatever the recorder needs. ShadowPlay needs the overlay to be reachable.

**Action**:
Something the player asks for with a hotkey, a controller combination or the tray: save a clip, start or stop a recording, pause it, take a screenshot, mark the moment.
_Avoid_: Command, shortcut

**Hotkey**:
The key, with what is held with it, that does an action while a game is in front. Each action has one or none.
_Avoid_: Shortcut, keybind, binding

**Controller combination**:
The controller buttons that do an action when all of them are down on one controller, while a game is in front. Each action has one or none, beside its hotkey. A single button is allowed and warned against.
_Avoid_: Gamepad shortcut, button binding, chord

**Activity**:
The running list of what the app did, shown in the window and written to a log file.
_Avoid_: Logs, history

**Report**:
The zip a player saves to the Desktop to send when asking for help: the newest log files, the settings file, and the app's and Windows's version, with the profile folder's and the recordings folder's paths replaced. It never holds a video.
_Avoid_: Diagnostics, bug report, dump
