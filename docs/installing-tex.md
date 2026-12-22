# Installing TeX

rtex typesets with LuaLaTeX, and it does not install LuaLaTeX for you. Install a TeX distribution
yourself, either [TeX Live](https://tug.org/texlive/) (on a Mac, [MacTeX](https://tug.org/mactex/))
or [MiKTeX](https://miktex.org/). rtex uses it unmodified. If
`lualatex --version` works in a terminal, you already have it: go to
[Check that rtex finds it](#check-that-rtex-finds-it).

rtex needs a LaTeX kernel from 2021 or later. TeX Live 2022 and newer have one, and so does an
up-to-date MiKTeX.

## TeX Live

The full TeX Live has every package, so a journal or university template works without further
installs. It takes more than 7 GB. The small one has LuaLaTeX and the common packages in about
1.5 GB, and you add the rest [as you need it](#adding-packages).

| System | Full | Small |
|---|---|---|
| Windows | [install-tl-windows.exe](https://mirror.ctan.org/systems/texlive/tlnet/install-tl-windows.exe) | the same installer: click **Advanced** and choose the small scheme |
| macOS | [MacTeX](https://tug.org/mactex/) | [BasicTeX](https://tug.org/mactex/morepackages.html) |
| Linux | the commands below, without `--scheme=small` | the commands below |
| Debian, Ubuntu | `sudo apt install texlive-full` | `sudo apt install texlive-luatex texlive-latex-extra biber` |

On Linux, this installs the small TeX Live into your home directory and needs no root:

```sh
curl -L https://mirror.ctan.org/systems/texlive/tlnet/install-tl-unx.tar.gz | tar -xz
cd install-tl-2*
perl ./install-tl --no-interaction --scheme=small --texdir="$HOME/texlive"
export PATH="$HOME/texlive/bin/x86_64-linux:$PATH"   # aarch64-linux on arm64; add it to your shell's profile
```

**Slow or failing download?** The installer picks a mirror near you. To choose one yourself, add
`--repository` with a [CTAN mirror](https://ctan.org/mirrors), for example
`--repository https://mirrors.tuna.tsinghua.edu.cn/CTAN/systems/texlive/tlnet` in mainland China.
To install without a network, use the [ISO image](https://tug.org/texlive/acquire-iso.html).

## MiKTeX

MiKTeX starts small and downloads packages when a document needs them. Follow its instructions for
[Windows](https://miktex.org/howto/install-miktex), [macOS](https://miktex.org/howto/install-miktex-mac)
or [Linux](https://miktex.org/howto/install-miktex-unx).

Then open **MiKTeX Console**, go to **Settings**, **General**, and choose
**Always install missing packages on-the-fly**. rtex runs LuaLaTeX in the background, where you
cannot answer MiKTeX's question about each package. Compile a small document once with `lualatex`
before you start rtex, so that MiKTeX downloads what LuaLaTeX itself needs.

CI tests rtex with MiKTeX on Windows only.

## Check that rtex finds it

```sh
rtex doctor
```

It prints the `lualatex` it found and its version. rtex looks on `PATH`. If your TeX is somewhere
else, or you have several, set `RTEX_TEXLIVE_BIN` to the directory that contains `lualatex`:

| Installation | Usual directory |
|---|---|
| TeX Live on Windows | `C:\texlive\2026\bin\windows` |
| MacTeX, BasicTeX | `/Library/TeX/texbin` |
| TeX Live on Linux | `/usr/local/texlive/2026/bin/x86_64-linux` |
| MiKTeX on Windows | `%LOCALAPPDATA%\Programs\MiKTeX\miktex\bin\x64` |

A program that was open during the installation still has the old `PATH`. Restart it.

## Adding packages

If a document stops with ``File `xyz.sty' not found``, add the package:

- TeX Live from tug.org, MacTeX, BasicTeX: `tlmgr install xyz`, with `sudo` on a Mac. If `tlmgr`
  does not know the name, `tlmgr search --global --file /xyz.sty` tells you which package has the file.
- Debian and Ubuntu: `apt install` the `texlive-…` package that has it.
- MiKTeX: nothing to do with on-the-fly installation on; otherwise use **Packages** in MiKTeX Console.

Documents that use biblatex also need the `biber` program. If it is missing, install it the same
way, as the package `biber`.
