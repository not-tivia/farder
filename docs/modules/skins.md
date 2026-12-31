# Skins and icons

> **File(s):** `client/src/themes/{base,finish}.css`, `client/src/themes/<id>/theme.css`, `client/src-tauri/src/themes.rs`, `client/src/components/{Icon,IconEditor,MemberAvatar,Face,Dialog,ChatWindow}.tsx`, `client/src/components/settings/{More,SettingsModal}.tsx`, `client/src/lib/iconPictures.ts`
> **Last reviewed:** 2026-12-26

## One base, small skins

- `base.css` holds every rule of the interface with a default. Each rule stands under a line `/*@ name */`.
- `<id>/theme.css` holds the variables of a skin and only the parts that differ, under the same names. A part replaces the whole part of that name.
- `finish.css` comes after them and is the same for all: how the main window is put together, icons, pictures of people, the box to write in.
- `compose` in `themes.rs` puts the three together. Its test fails for a name `base.css` does not have, for a name used twice and for an unclosed rule.

**A new element:** its rule goes in `finish.css` (or `base.css` with a name), in the variables of the skins, once. A colour written out goes in a skin and nowhere else.

Variables `finish.css` adds: `--f-ink` words, `--f-dim` quiet words, `--f-head` headings, `--f-link` words in the accent colour (not `--xp-blue` itself), `--f-box` a box in the page, `--f-line` its line, `--f-hover`, `--f-on` words on the accent colour (dark or light by itself),
`--f-soft` how round corners are (1 as drawn, Visor 0.2; write a radius as `calc(10px * var(--f-soft, 1))`).

## People's own skins and backgrounds

A skin somebody made with the customizer is a whole file in their `themes` folder. `with_finish` gives it today's `finish.css` when it is loaded, before the customizer's own
rules, so those win. **Therefore `finish.css` uses plain class selectors only, never `:root ...` or an id in front, and no `!important` on colours or backgrounds:** a heavier rule there would
switch off somebody's background picture. The regions people can change: `client/src/lib/customizer/regions.ts`.

## Icons

`<Icon name="..." slot="..." />`. `name` is the drawing (`Icon.tsx`), `slot` the place, needed when one drawing stands in several places (the microphone in the message box and in a call).
No emoji and no plain characters as icons.

**Change icons** (the menu on your own name, or Settings, Appearance): while it is on, a picture dropped on an icon replaces it, a click on an icon picks a file, a right-click puts it back,
Escape or "Done" ends it. Buttons do nothing else meanwhile, and `MessageInput` leaves dropped files alone (`editingIcons`). Pictures are made at most 128 pixels, kept in
`localStorage` (`farder.icons`, by slot, so **do not rename a slot**), for every skin, on this computer only, and shown in all of Farder's windows.

## Pictures of people

`MemberAvatar` draws a profile picture, or the first letter in a colour made from the name (`hueOf`); names in the chat take the same colour. `Face` does it for a row of the buddy list,
also for people from a chat service.

## Dialogs and settings

- A small dialog is `<Dialog title onClose>` (`Dialog.tsx`): title, cross, a body that scrolls when the window is low. No overlay or card styles of its own.
- The way out (`Cancel`, `Back`, `Close`) is `className="xp-button quiet"`; the thing the dialog is for is `xp-button`.
- Your settings, server settings and channel settings share one window: `.modal-dialog.settings-modal`, sections on the left (`.settings-nav-item`, in groups), cards on the right
  (`.connect-section` or `SettingsSection`, heading `.connect-section-title`). A new section goes in a group in `SettingsModal.tsx` or `ServerSettingsDialog.tsx` (`TABS`).
- A tick box in a dialog is a `<label><input type="checkbox" /> <span>words</span></label>`: `finish.css` draws it as a switch at the end of the line. Keep the words in one element.
- Explanations: one short line in `.settings-help`; the rest in `<More>` (`settings/More.tsx`), closed at first. **What somebody must know before they switch something on (an account at risk,
  who can read along, a download) stays outside `More`.**
- Small chat windows (`ChatWindow.tsx`): the others left, oneself right in another tint, the name once above a run of lines.

## What each skin is

Velvet: a warm light from the corner. Nocturne: neon, the chosen things glow. Dark: greys only. Candy: sprinkles. Hello Kitty: gingham. Luna: Windows XP, with its buttons.
Bubblegum: Luna's window in hot pink. Visor: olive armour, a gold visor, nearly square corners (its own design, no names or art of a game in it). Messenger 2005: lavender frames, indigo bars,
light lists, after the mock-up Farder started from (the feel only, none of its pictures or logos).
That lives in the skin's own `theme.css` (backgrounds of the lists, `.channel-item.active`, `.xp-button`); sizes and places are the same in all of them and belong in `finish.css`.
Words on the accent colour take `--f-on`, never white: on the pinks white cannot be read. Words on the title bars and the server's name take `--f-bar` where a skin sets it (Candy, Hello Kitty).
A role's colour for words goes through `roleInk()` (`lib/roleInk.ts`): people pick yellow for a light skin and navy for a dark one.
`client/tests/skins.test.mjs` calculates the skin's own colours; the self-test `themes` measures every text on screen and lists what is below 4.5.
