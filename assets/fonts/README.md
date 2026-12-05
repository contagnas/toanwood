# Music-symbol fallback

`NotoMusic-Regular.ttf` is the unmodified Noto Music 2.004 font, copyright 2022
The Noto Project Authors, licensed under SIL OFL 1.1 (see `OFL.txt`).

Source: https://github.com/google/fonts/tree/76321256001b61f49827d5176183cca77823bea6/ofl/notomusic

SHA-256: `aeb2998c380f5807cda77e1d94e4ac596429cb74d4fffb8da279d4f3144c0eae`.

The UI embeds this font as a fallback for missing music glyphs (including
U+266D FLAT, U+266E NATURAL and U+266F SHARP) in both text families. It keeps
egui's existing fonts for ordinary text. No system-font discovery or runtime
download is required.

The music face uses staff-oriented metrics. The UI applies an upward offset
of 0.3 times the text size to align accidentals with the note letters; glyph
coverage and cap-line alignment at both UI sizes have regression tests.
