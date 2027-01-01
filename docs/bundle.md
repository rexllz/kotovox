# Kotovox @VERSION@ for Linux

Type Pinyin and English together in Fcitx 5, or hold right Alt and speak. Both run on your computer.

You need x86-64 and a working Fcitx 5.1.12 or newer. That covers Debian 13, Ubuntu 26.04, Fedora 43, Arch Linux and newer releases. New to Fcitx 5? [Set it up first](https://fcitx-im.org/wiki/Setup_Fcitx_5).

## Install

Run one of these from this folder as your normal user. The installer writes only to your user folders, downloads the models and the dictionary from their own projects and checks them against fixed checksums.

```sh
./install.sh           # typing, about 100 MiB
./install.sh --voice   # typing and dictation, about 270 MiB
```

Then restart Fcitx, open `fcitx5-configtool` and add **Kotovox**. Check it with `~/.local/bin/kotovox status`. Type `niaho` and press Space: you should get 你好.

## Remove

Switch to another keyboard, remove Kotovox in `fcitx5-configtool` and run `./install.sh --uninstall`. Your settings and remembered words stay.

## Source and licenses

Kotovox is free software under [GPL-3.0-only](LICENSE). The matching source is at <https://github.com/rexllz/kotovox/tree/v@VERSION@>, with the build script `package-linux.sh`. See the [third-party notices](THIRD_PARTY_NOTICES.md) and the [licenses of the libraries inside](THIRD-PARTY-LICENSES.txt).

[User guide](https://github.com/rexllz/kotovox/blob/v@VERSION@/docs/guide.md) · [Privacy and security](https://github.com/rexllz/kotovox/blob/v@VERSION@/SECURITY.md)
