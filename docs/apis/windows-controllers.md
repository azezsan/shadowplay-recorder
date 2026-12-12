# Windows: hearing controller buttons while a game is in front

What `recorder-core` relies on from Windows to hear a controller combination. The one call is in `crates/core/src/platform/windows.rs` (`controller_state`); the rules that use it are in `crates/core/src/controller.rs`. The hotkeys thread of the app (`crates/app/src/hotkeys.rs`) makes every call, between its looks at the keys.

The call is XInput's, documented by Microsoft ([XInputGetState](https://learn.microsoft.com/en-us/windows/win32/api/xinput/nf-xinput-xinputgetstate), [XINPUT_GAMEPAD](https://learn.microsoft.com/en-us/windows/win32/api/xinput/ns-xinput-xinput_gamepad), [Getting started with XInput](https://learn.microsoft.com/en-us/windows/win32/xinput/getting-started-with-xinput)). **None of this has run on Windows**: it type-checks and lints for the Windows target on macOS. The owner's check of the recorder (#90) is its first real run.

## What is relied on

- **`XInputGetState(place, state)`** fills in the state of the controller in one of four places, 0 to 3, and returns 0 (`ERROR_SUCCESS`). With no controller there it returns `ERROR_DEVICE_NOT_CONNECTED`; any return but 0 is read as "no controller". The `windows` crate links it from `xinput1_4.dll`, which is part of Windows 8 and later. The feature is `Win32_UI_Input_XboxController`; no new crate.
- **The buttons are bits of `wButtons`**: D-pad up `0x0001`, down `0x0002`, left `0x0004`, right `0x0008`, Start (Menu) `0x0010`, Back (View) `0x0020`, left stick pressed `0x0040`, right stick pressed `0x0080`, left bumper `0x0100`, right bumper `0x0200`, A `0x1000`, B `0x2000`, X `0x4000`, Y `0x8000`. The table is in `controller.rs` (`BUTTONS`), tested against these values.
- **A trigger is a number, 0 to 255.** It counts as down above 30, Microsoft's `XINPUT_GAMEPAD_TRIGGER_THRESHOLD`.
- **Asking an empty place is slow.** Microsoft says not to do it every frame and to look for new controllers every few seconds. An empty place is asked again after 80 looks (two seconds), so a controller plugged in is heard within two seconds. No place is asked at all while no action has a combination and no box waits.
- **Each place is one controller.** That is what makes "all its buttons down on one controller" checkable: the buttons of place 0 and place 1 are never added together.

## What XInput does not give

- **Only XInput controllers.** Xbox controllers, and others that present themselves as one (many do, some by a switch on the controller). A PlayStation or Switch controller is seen only when something makes it look like an Xbox one (Steam Input does while a Steam game runs, DS4Windows always). Reading those directly would need another API (`Windows.Gaming.Input` or raw HID).
- **Not the Xbox (Guide) button.** `XInputGetState` leaves it out, and Game Bar uses it.
- **The names are an Xbox controller's.** On another make the same places have other names.

## What the owner's check (#90) must show

1. On the Hotkeys page, clicking the "On a controller" box of an action, pressing LB+RB together and letting go shows "LB+RB" in the box. While the box waits, pressing a combination another action has does not do that action.
2. Over a full-screen game, LB+RB then does the action, once per press, and holding it for two seconds still does it once.
3. The same with the game in front and the app's window closed to the tray: Microsoft's pages do not say that XInput answers a program that is not in front. It is believed to (a game stops listening by itself, with `XInputEnable`), and this is the check of it.
4. With two controllers, LB on one and RB on the other does nothing.
5. A single button set as a combination shows the warning and still works.
6. A controller plugged in after the app started is heard within a few seconds.
7. Over a game run as administrator: not known. The keys are hidden from the app there; whether XInput is too is unseen.

## Not known yet

- Whether Steam Input, which hides the real controller from a game and shows it a made-up one, leaves the app seeing one controller, two, or the made-up one with buttons remapped.
- Whether LT and RT past 30 of 255 feels right, or fires from a resting finger on a worn trigger.
