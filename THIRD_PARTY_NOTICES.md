# Third-Party Notices

This project incorporates or relies on the following third-party assets, libraries, and tools. Their respective licenses and notices are detailed below.

---

## 1. Clean-Room Display Layout Asset (`assets/Texture.acf`)

`assets/Texture.acf` is an original, clean-room 1-page display layout containing only newly generated solid/rounded metric bar graphics and a rasterized glyph atlas of the open-source **Inconsolata** font. It contains **no** proprietary Positivo images, artwork, icons, or extra pages.

### Inconsolata Font
- **Copyright:** Copyright (c) 2006–2019 Raph Levien (`https://levien.com/type/myfonts/inconsolata.html`)
- **License:** **SIL Open Font License 1.1 (OFL-1.1)**
- **Reference:** https://scripts.sil.org/OFL
- **Summary of Permissions and Conditions (OFL-1.1):**
  - The font and its rasterized glyph atlas may be freely used, studied, modified, and redistributed (embedded or bundled) in free or commercial software, provided the font itself is not sold by itself.
  - Modified or unmodified versions of the font must retain the copyright notice and OFL-1.1 license, and modified versions cannot use the Reserved Font Name unless explicitly permitted.
  - Any software bundling or embedding the font may be distributed under its own license (here, MIT), while the font remains governed by SIL OFL 1.1.

---

## 2. Rust Dependencies (`Cargo.toml`)

The compiled `r15-minitela.exe` binary statically links the following direct Rust crate dependencies (and their standard transitive dependencies):

### `serialport` (v4.7)
- **Repository:** https://github.com/serialport/serialport-rs
- **License:** **Mozilla Public License 2.0 (MPL-2.0)** (`https://www.mozilla.org/en-US/MPL/2.0/`)

### `windows-sys` (v0.59)
- **Repository:** https://github.com/microsoft/windows-rs
- **License:** **MIT OR Apache-2.0**

### `winresource` (v0.1, build-dependency)
- **Repository:** https://github.com/mxre/winres
- **License:** **MIT**

---

## 3. Windows Installer Tooling

### Inno Setup 6
- **Authors:** Jordan Russell and Martijn Laan (`https://jrsoftware.org/isinfo.php`)
- **License:** **Inno Setup License** (`https://jrsoftware.org/files/is/license.txt`)
- **Usage:** Used to package the Windows per-user setup executable (`r15-minitela-vX.Y.Z-setup.exe`).
