# Design

The interface should read like a part of Stardew Valley. It uses two pixel fonts and the game's own textures, cut from the player's copy at run time. Without a game it uses similar free art. Read this before adding a screen.

## The 4px grid

One art pixel is 4px on screen. Every size, padding and position is a multiple of 4px, so art pixels stay whole at 100, 125, 150, 175 and 200% scaling.

- `Theme.grid(length)` rounds up. Use it for sizes that depend on text.
- `Theme.snap(length)` rounds to the nearest step. Use it for positions that move.

## Tokens

All of them are in `crates/app/ui/theme.slint`.

| Color | Use |
|---|---|
| `Theme.ink` | Text, focus outline, the dim behind a dialog |
| `Theme.soft` | Secondary text, plain borders |
| `Theme.slot` | Empty places: scroll track, thumbnail, the window without a sky |
| `Theme.light` | Hover, text on a dark fill |
| `Theme.button` | The chosen item, the current step, the outline of a focused text field |
| `Theme.danger` | Errors and problems |
| `Theme.ok` | Good news, such as an installed SMAPI |

Type: `Theme.size-body` (20px), `Theme.size-title` (24px) and `Theme.size-page` (32px). `Title` is Pixelify Sans bold, for names, headings and button labels. `Body` is Jersey 20, for everything else.

## Components

All in `widgets.slint`, except the dialog base.

| Component | When to use it |
|---|---|
| `Panel` | The window's content area and dialogs. 24px border |
| `RowFrame` | One row of a list. 20px border |
| `Bubble` | Menus, toasts and other small boxes. 16px border |
| `Title`, `Body` | All text |
| `GameButton` | An action. `primary: false` for the secondary ones, `filled` for a percentage |
| `Dots` | Something is on its way. `loading` already adds it to buttons |
| `ActionButton` | The one button of a mod. Its text and color follow `InstallState` |
| `CloseButton` | Closes a dialog, top right. `Modal` already adds it |
| `Segmented` | A few choices, all visible |
| `Select` | Many choices in a menu |
| `Switch` | On or off |
| `Field` | One line of text |
| `Tab` | A top level page |
| `SideItem` | A choice in a page's left column. The page moves the choice with the arrow keys |
| `Link` | Opens a web page |
| `Notice` | A warning with an action, in a column |
| `Banner` | The same across a whole page |
| `EmptyState` | An empty list: why it is empty and what to do |
| `ScrollBar` | Goes with a `ListView` or `Flickable`: `offset <=> list.content-y` |
| `Icon`, `Sprite` | Art at a whole number of physical pixels |

Anything clickable inherits `Control`, which handles mouse, keyboard focus, Enter and Space, hover, disabled and accessibility. Give it a `label`. Set `modal: true` inside a dialog or a toast, otherwise Tab skips it while a dialog is open. Set `tab-stop: false` in a list that moves with the arrow keys.

Dialogs inherit `Modal` (`dialogs.slint`). It dims the page, closes on a click outside, and puts the X first with the focus on it. A question sets `closable: false`, answers with its own buttons and focuses the safe one. Keep the area under the X clear with `padding-right: 48px`.

## Art

- The art comes from the user's game. Until it is read, and without a game, the interface shows the free art in `ui/art`, credited in `theme.slint`. Check it with `--free-art`. Never commit the game's art.
- `Icon` and `Sprite` size and place art on whole physical pixels. A plain `Image` does not.
- Frames use our own nine-slice. Slint's ties the image density to logical pixels, which breaks at 125, 150 and 175%.
- A new piece goes in `PIECES` in `src/art.rs`, with a property in `global Art` and a free image in `ui/art` as its default. Those are stored at 12 pixels per art pixel, with every edge moved one pixel up and left (`BIAS` in `src/art.rs`). Where two colors meet on a slice edge of a frame, leave that edge unmoved, because stretching turns the stray pixel into a band.

## Motion

| Token | For |
|---|---|
| `Motion.quick` (120ms) | Feedback to a click or a key |
| `Motion.enter` (200ms) | Something appears |
| `Motion.step` (240ms) | One step gives way to the next |
| `Motion.hop` (160ms) | Between two hops of `Dots` |
| `Motion.open` (2s) | How long a button that opens another window looks busy |
| `Motion.ease` | `cubic-bezier(0.23, 1, 0.32, 1)` |

- Moving positions go through `Theme.snap`, so things move 4px at a time, like in the game.
- To animate an entrance, animate a `remaining` property from 1 to 0 in `init` and offset by `Theme.snap(distance * remaining)`. `Modal` and `ToastView` do this.
- A pressed button drops its content 4px, without `animate`.
- A download fills the button from the left (`filled`).
- Do not animate tabs, pages, hover or lists, which people use all the time and by keyboard.
- Only animate small areas. The software renderer takes 7 to 16ms to redraw the whole window, so nothing moves in the background.
- Closing is instant.
- Slint already turns animations off when Windows animation effects are off. No code is needed.

## Answering a click

- Everything that inherits `Control` plays a sound. `sound` picks another one than `Sound.click`.
- Work that can take more than an instant sets `loading`: the button shows `Dots` instead of its text, keeps its width and takes no other click. Use `enabled: false` only for what cannot be done now.
- A button that opens a web page, a folder, a file dialog or the game sets `opens`, because nothing tells us when the other window shows.
- Explore keeps the old rows, dimmed, while it waits for new ones. An empty list sets `loading` on its `EmptyState`.
- `src/sound.rs` maps each `Sound` to the game's effect. A new one must be a cue that plays one wave of at most 1 MiB, without events or variations.
- Check with `snapshot <page> <out.png> --busy`.

## Words

- Every text is in `@tr`, with its Portuguese in `crates/app/lang/pt/LC_MESSAGES/stardew-mod-manager.po`. `tests/translations.rs` fails on a missing or unused translation.
- The app speaks in first person: "I couldn't find Stardew Valley."
- Short, plain sentences. An error says what happened and what to do.
- A button says what happens: "Install 1 mod", "Stop waiting", "Close and set up".
- Rust sends codes and numbers. `Tr` in `text.slint` turns them into text.

## Checks

`cargo test -p stardew-mod-manager` runs `tests/design.rs`, which reads every `ui/*.slint` file and fails on:

- a number of `px` that is not a multiple of 4 (`1px` is allowed, to convert units);
- outside `theme.slint`: a six digit hex color, a literal `font-size:` or a literal `duration:`.

It only reads what is written. Computed sizes are on you: use `Theme.grid` and `Theme.snap`.

## Gallery

`ui/gallery.slint` shows the colors, the type and the components on one page. The app never opens it. Add a new shared component there, then render it:

```
cargo run --profile dev-fast -p stardew-mod-manager --example snapshot -- gallery gallery.png
```

`--scale 1.5`, `--lang pt` and `--free-art` work here as for every other page. Without `--free-art` the game must be installed.
