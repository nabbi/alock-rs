# Matrix theme

`matrix` is a full-screen green terminal rain: columns of falling glyphs with
a bright white-green head, a fading green trail and occasional gaps. A compact
auth terminal sits in the middle of each monitor.

```sh
xss-lock -- alock-rs -bg matrix -cursor terminal
alock-rs -bg 'matrix:color=#00ff41,fps=24,speed=1.2,density=80' -cursor terminal:size=64 -demo 20
```

| option | values |
|---|---|
| `color=C` | rain and panel colour, default `#00ff41` (`#rgb`, `#rrggbb` or a named color) |
| `fps=N` | animation cadence, 1–60, default 30 |
| `speed=N` | fall speed multiplier, 0.1–8, default 1 |
| `density=0-100` | percentage of columns that rain, default 75 |

Use `-cursor terminal` (or its alias `console`) for a matching green
terminal-window cursor: a rounded square outline with a `>` prompt and a block
cursor blinking every 500 ms. `size=PX` (16–512, default 48), `color=C`
(default `#00ff41`) and `steady` (no blink) tune it.

Clicking sends a short bright ring through the columns near the pointer. The
auth panel shows the usual state: `ENTER ACCESS CODE`, masked input blocks,
`VERIFYING`, `ACCESS DENIED`, Caps Lock warning and PAM messages. The terminal
stays hidden while the lock screen is idle and appears on the first key press.

Typing `morpheus` triggers a cosmetic easter egg: the rain goes blank and a
white rabbit runs across the screen, then the normal Matrix lock returns.
Authentication is unaffected—the word is still passed to the auth module like
any other password. Typing, clicks and pulses are cosmetic and never change
authentication.

## The font

The film's digital rain was not set in an off-the-shelf font: it was a custom
effect built from mirrored half-width Japanese katakana, Latin letters and
numerals. Fan recreations exist (for example *Matrix Code NFI*), but no font
file is needed or shipped here. This theme draws every glyph from the built-in
5x7 bitmap font in `src/font.rs`, which includes an original set of half-width
katakana strokes, and mirrors some cells as the film did. Because the glyphs
are code, there are no font dependencies and the screenshots stay reproducible.
