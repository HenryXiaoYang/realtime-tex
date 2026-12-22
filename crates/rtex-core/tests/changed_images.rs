//! A figure file overwritten while the live engine runs: the next live compile reads the new
//! file, as a full run would, instead of the size and the image it has from the old one. Skipped
//! without lualatex.

use rtex_core::capture::run_capture;
use rtex_core::eligibility::Policy;
use rtex_core::engine::{CompileResult, FastServer};
use rtex_core::layout::LayoutStore;
use rtex_core::texlive::TexLive;
use rtex_dl::Item;
use std::path::Path;

/// Four images in one unit: the first is used again after the second, the last is in math.
const DOC: &str = "\\documentclass{article}\n\\usepackage{graphicx}\n\\begin{document}\n\
    \\begin{figure}\n\\centering\n\\includegraphics[width=3cm]{a}\n\
    \\includegraphics[width=2cm]{my b.png}\n\\includegraphics[width=3cm]{a}\n\
    $x=\\includegraphics[width=1cm]{c.png}$\n\\caption{Three plots.}\n\\end{figure}\n\nWords.\n\\end{document}\n";

/// A one-page PDF of `w` x `h` bp.
fn pdf(w: u32, h: u32) -> Vec<u8> {
    let mut out = String::from("%PDF-1.4\n");
    let mut xref = String::from("xref\n0 4\n0000000000 65535 f \n");
    let page = format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 {w} {h}]/Resources<<>>>>");
    for (i, body) in [
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Kids[3 0 R]/Count 1>>",
        &page,
    ]
    .iter()
    .enumerate()
    {
        xref += &format!("{:010} 00000 n \n", out.len());
        out += &format!("{} 0 obj{body}endobj\n", i + 1);
    }
    let start = out.len();
    out += &format!("{xref}trailer<</Size 4/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n");
    out.into_bytes()
}

/// A grey PNG header of `w` x `h` pixels: LuaTeX reads the pixels only when it ships the image.
/// `pad` bytes after the end marker make the file size differ.
fn png(w: u32, h: u32, pad: usize) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend((data.len() as u32).to_be_bytes());
        let body = [kind, data].concat();
        let mut crc = !0u32;
        for b in &body {
            crc ^= *b as u32;
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
            }
        }
        out.extend(&body);
        out.extend((!crc).to_be_bytes());
    }
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut head = [w.to_be_bytes(), h.to_be_bytes()].concat();
    head.extend([8, 0, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &head);
    chunk(&mut out, b"IDAT", &[]);
    chunk(&mut out, b"IEND", &[]);
    out.resize(out.len() + pad, 0);
    out
}

/// The images of a result in order: the file `images_info` names and height over width.
fn images(res: &CompileResult) -> Vec<(String, f64)> {
    assert_eq!(res.status, "ok", "{:?}", res.errors);
    let dl = res.dl.as_ref().unwrap();
    dl.lines
        .iter()
        .flat_map(|l| l.items.iter())
        .chain(dl.other.iter())
        .filter_map(|it| match it {
            Item::Image {
                index,
                width,
                height,
                ..
            } => Some((
                res.images[&index.to_string()].file.clone(),
                (*height as f64 / *width as f64 * 100.0).round() / 100.0,
            )),
            _ => None,
        })
        .collect()
}

struct Live {
    srv: FastServer,
    uid: i64,
    src: String,
}

impl Live {
    fn compile(&mut self) -> CompileResult {
        self.srv.compile(self.uid, &self.src).unwrap().0
    }
}

fn start(tl: &TexLive, root: &Path, project: &Path, generation: u64) -> Live {
    let cap = run_capture(tl, project, "main.tex", &root.join("cap"), true).unwrap();
    let preamble = rtex_core::split_preamble(DOC).unwrap().0.to_string();
    let policy = Policy::from_preamble(&preamble, &[], &[]);
    let (store, files) = LayoutStore::offline(&cap, project, "main.tex", &policy).unwrap();
    let mut srv = FastServer::spawn(
        tl,
        project,
        &root.join("serve"),
        &preamble,
        generation,
        None,
    )
    .unwrap();
    let (eu, id) = store
        .mapped_units()
        .into_iter()
        .find(|(eu, _)| eu.name() == Some("figure"))
        .unwrap();
    srv.set_context(eu.uid, &eu.context_json()).unwrap();
    Live {
        srv,
        uid: eu.uid,
        src: files.fast_source(id).unwrap().to_string(),
    }
}

#[test]
fn a_live_compile_reads_an_overwritten_figure_file() {
    let Ok(tl) = TexLive::discover() else {
        eprintln!("SKIP: no lualatex");
        return;
    };
    let root = std::env::temp_dir().join(format!("rtex-changed-images-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let write = |name: &str, data: &[u8]| std::fs::write(project.join(name), data).unwrap();
    let want_all = |a: f64, b: f64, c: f64| {
        [("a.pdf", a), ("my b.png", b), ("a.pdf", a), ("c.png", c)].map(|(f, r)| (f.to_string(), r))
    };
    let want = |a: f64, b: f64| want_all(a, b, 1.0);
    write("main.tex", DOC.as_bytes());
    write("a.pdf", &pdf(100, 50));
    write("my b.png", &png(100, 50, 0));
    write("c.png", &png(100, 100, 0));
    let mut live = start(&tl, &root, &project, 1);
    assert_eq!(images(&live.compile()), want(0.5, 0.5));

    // only the first file changes: the second image keeps its own entry
    write("a.pdf", &pdf(100, 200));
    assert_eq!(images(&live.compile()), want(2.0, 0.5));
    write("my b.png", &png(100, 300, 1));
    let res = live.compile();
    assert_eq!(images(&res), want(2.0, 3.0));

    // the unit is what an engine started on the new files makes of it
    let mut fresh = start(&tl, &root, &project, 2);
    let expect = fresh.compile();
    let size = |r: &CompileResult| r.dl.as_ref().map(|d| (d.width, d.height, d.depth));
    assert_eq!(size(&res), size(&expect));

    // a file still being written, or gone, leaves the last good image in place
    let whole = pdf(100, 1000);
    write("a.pdf", &whole[..whole.len() / 2]);
    assert_eq!(images(&live.compile()), want(2.0, 3.0));
    write("a.pdf", b"");
    std::fs::remove_file(project.join("my b.png")).unwrap();
    assert_eq!(images(&live.compile()), want(2.0, 3.0));
    write("a.pdf", &whole);
    assert_eq!(images(&live.compile()), want(10.0, 3.0));
    write("c.png", &png(100, 200, 1));
    assert_eq!(images(&live.compile()), want_all(10.0, 3.0, 2.0));

    let _ = live.srv.shutdown();
    let _ = fresh.srv.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}
