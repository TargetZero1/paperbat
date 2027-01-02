# Bengali shaping fixture

`PaperbatBengaliTest-Regular.ttf` is a reduced, renamed test-only derivative of
Noto Sans Bengali Regular (Debian `fonts-noto-core`, upstream Noto Fonts,
https://github.com/googlefonts/noto-fonts). The original is licensed under the
SIL Open Font License 1.1, included in `PaperbatBengaliTest-OFL.txt`. The
source font is version 2.001 (SHA-256
`9bb35b3547829ecc42041b6017e87fd4c5f1da1edcd00f59171777050f346018`).
The fixture was subset with fontTools 4.61.1 (all layout features preserved) to:

```
ক্ষিত্র জ্ঞান শ্রদ্ধা কি কো র্কি চাঁদ ক্‌ষ ক্‍ষ ১২৩। বাংলা নতুন যুক্তাক্ষর
```

Its family and PostScript names were replaced with `Paperbat Bengali Test` and
`PaperbatBengaliTest-Regular` respectively. The fixture is not installed or
bundled in release builds. It isolates the shaping test from host font choices.
