//! Демо-режим `oversize demo --tour`: проходить усі кроки до кінця, прибирає за собою,
//! виходить на вимогу; карта з демо проходить перевірку кожної кнопки в jsdom (якщо є Node).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const STEPS: [&str; 8] = [
    "Підготовка: окрема тимчасова тека",
    "Вантаж і автопоїзд",
    "Правила країни",
    "Маршрут з повним виключенням небезпечних зон",
    "План дозволів і погоджень",
    "Чернетки документів у тимчасовій теці",
    "Показ на офлайн-карті",
    "Прибирання",
];

fn base(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ot-tour-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn tour(dir: &Path, extra: &[&str], stdin: Option<&str>) -> (bool, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_oversize"));
    c.args(["demo", "--tour", "--pause-ms", "0", "--tour-dir"])
        .arg(dir)
        .args(extra)
        // демо не повинне залежати від теки запуску чи даних користувача
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut ch = c.spawn().unwrap();
    {
        let mut si = ch.stdin.take().unwrap();
        if let Some(s) = stdin {
            si.write_all(s.as_bytes()).unwrap();
        }
    }
    let o = ch.wait_with_output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
    (o.status.success(), out)
}

fn entries(d: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect()
}

#[test]
fn tour_runs_every_step_and_cleans_up() {
    let d = base("full");
    let (ok, out) = tour(&d, &[], None);
    assert!(ok, "{out}");
    let mut at = 0;
    for (i, s) in STEPS.iter().enumerate() {
        let head = format!("Крок {} з 8: {s}", i + 1);
        let p = out[at..]
            .find(&head)
            .unwrap_or_else(|| panic!("немає «{head}»:\n{out}"));
        at += p;
    }
    assert!(out.contains("Демо завершено."));
    // безпека: мінне застереження показано як є, зону виключено
    assert!(out.contains("Програма не виявляє мін"));
    assert!(out.contains("✖ уникнуто: небезпечна зона"));
    // чернетки й карта створювалися, а потім усе прибрано
    assert!(out.contains("чернетка: ") && out.contains("karta.html"));
    assert!(out.contains("Тимчасову теку видалено"));
    assert!(entries(&d).is_empty(), "залишилося: {:?}", entries(&d));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn tour_quit_midway_cleans_up() {
    let d = base("quit");
    // Enter, Enter, Enter (кроки 1–3), потім q перед кроком 4
    let (ok, out) = tour(&d, &["--step"], Some("\n\n\nq\n"));
    assert!(ok, "{out}");
    assert!(out.contains("Крок 3 з 8"));
    assert!(!out.contains("Крок 4 з 8"));
    assert!(out.contains("Вихід із демо"));
    assert!(entries(&d).is_empty(), "залишилося: {:?}", entries(&d));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn tour_keep_leaves_map_with_demo_button_and_jsdom_checks_every_button() {
    let d = base("keep");
    let (ok, out) = tour(&d, &["--keep"], None);
    assert!(ok, "{out}");
    let e = entries(&d);
    assert_eq!(e.len(), 1);
    let karta = e[0].join("karta.html");
    let html = std::fs::read_to_string(&karta).unwrap();
    for id in [
        "id=\"demo\"",
        "id=\"dpause\"",
        "id=\"dback\"",
        "id=\"dnext\"",
        "id=\"dexit\"",
    ] {
        assert!(html.contains(id), "немає {id}");
    }
    assert!(html.contains("Програма не виявляє мін"));
    assert!(e[0].join("plan_dozvoliv.md").exists());
    assert!(e[0].join("docs/zayava_dozvil_na_rukh.docx").exists());

    // jsdom: демо до кінця + кожна кнопка (потрібні Node і `npm ci` у tools/karta-test)
    let kt = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/karta-test");
    let has_node = Command::new("node").arg("--version").output().is_ok();
    if has_node && kt.join("node_modules/jsdom").is_dir() {
        let o = Command::new("node")
            .arg(kt.join("test.mjs"))
            .arg(&karta)
            .output()
            .unwrap();
        let s =
            String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "jsdom-перевірка карти впала:\n{s}");
        assert!(s.contains("Усе гаразд"), "{s}");
    } else {
        eprintln!("ПРОПУЩЕНО jsdom-перевірку: немає node або tools/karta-test/node_modules (cd tools/karta-test && npm ci)");
    }
    std::fs::remove_dir_all(&d).unwrap();
}
