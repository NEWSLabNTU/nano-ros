//! `nros rt`: the real-time compiler's views of an image, drawn from the
//! levels its last build wrote.
//!
//! Every view is rendered from those files and computes nothing of its own,
//! so it always agrees with the verdicts the build printed. Build the image
//! first; a view of an image with no levels says why it has none.

// RFC-0151 D10, M2-3 of #6327. The formats live in `nros-rt-views`.

use crate::cmd::rt_levels::{self, LevelFile};
use clap::{Args as ClapArgs, Subcommand};
use eyre::{Result, WrapErr, bail, eyre};
use nros_rt_driver::Emit;
use nros_rt_views::{LevelMap, Levels, Table, Utilisation};
use std::path::{Path, PathBuf};

/// The `nros rt` verbs.
#[derive(Debug, Subcommand)]
pub enum Verb {
    /// The response-time table: per callback, C with its evidence, T, J, D,
    /// B, R, the slack, the rule that gave R and its verdict.
    Table(ViewArgs),
    /// The priority and level map: per core, the levels, their kernel
    /// priorities and classes, and the callbacks in each.
    Levels(ViewArgs),
    /// Utilisation: per core and per level, U, the bound that applies and
    /// the headroom.
    Util(ViewArgs),
    /// The chain waterfall: per event chain and input route, each step's
    /// terms, their sum against the chain's `max_latency`, and whether the
    /// requirement is met, missed or not shown (naming what is missing).
    Chains(ChainsArgs),
    /// Sensitivity: per callback with a stated C, how far that C can grow
    /// before a verdict that holds today is lost, and which callback is first
    /// not shown to meet its deadline.
    Sensitivity(ViewArgs),
    /// Bound against observation: per callback, the observed maxima of a run
    /// (response time, execution time, missed deadlines) beside the bounds
    /// the analysis gave. An observation above its bound is an error: the
    /// bound was not one, so a fact it rests on is wrong.
    Compare(CompareArgs),
    /// Export the image's levels for other tools: `json` (the four levels in
    /// one versioned document), `dot` (a Graphviz graph: the levels, the
    /// topics, or the event chains) or `amalthea` (an Eclipse APP4MC model
    /// for a third-party timing tool).
    Export(ExportArgs),
    /// Write every view and the findings into one self-contained HTML page
    /// that needs no network, for review or to attach to a pull request.
    Report(ReportArgs),
}

/// Which image's levels to read.
#[derive(Debug, ClapArgs)]
pub struct Selection {
    /// The image, as its level files are named. Omitted: the one image the
    /// build directory holds levels for.
    pub image: Option<String>,

    /// The build directory the levels are read from.
    #[arg(long, value_name = "DIR", default_value = "build")]
    pub build_dir: PathBuf,
}

/// A view's arguments.
#[derive(Debug, ClapArgs)]
pub struct ViewArgs {
    #[command(flatten)]
    pub selection: Selection,

    /// Print the view's versioned JSON instead of text.
    #[arg(long)]
    pub json: bool,
}

/// The chain waterfall's arguments.
#[derive(Debug, ClapArgs)]
pub struct ChainsArgs {
    #[command(flatten)]
    pub view: ViewArgs,

    /// Only this `event_chains` entry.
    #[arg(long, value_name = "ID")]
    pub chain: Option<String>,
}

/// The comparison's arguments.
#[derive(Debug, ClapArgs)]
pub struct CompareArgs {
    /// The run's observations: an `nros.rt.observed/1` file of per-callback
    /// counters.
    pub observed: PathBuf,

    #[command(flatten)]
    pub view: ViewArgs,
}

/// The export's format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum ExportFormat {
    /// The four level files in one versioned document.
    Json,
    /// A Graphviz graph (`--graph`).
    Dot,
    /// An Eclipse APP4MC AMALTHEA model (XMI, `.amxmi`): cores, tasks,
    /// runnables, priorities, activations and event chains.
    Amalthea,
}

/// Which Graphviz graph `--format dot` draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum ExportGraph {
    /// Per core, the levels with their kernel priorities and the callbacks
    /// in each.
    #[default]
    Levels,
    /// Publishing paths, topics, the callbacks they release and the paths
    /// those run.
    Topics,
    /// Each event chain's input routes, step by step.
    Chains,
}

/// The export's arguments.
#[derive(Debug, ClapArgs)]
pub struct ExportArgs {
    #[command(flatten)]
    pub selection: Selection,

    /// What to write.
    #[arg(long, value_enum)]
    pub format: ExportFormat,

    /// With `--format dot`, which graph.
    #[arg(long, value_enum, default_value_t)]
    pub graph: ExportGraph,

    /// Where to write it. Defaults to standard output.
    #[arg(long, short = 'o', value_name = "FILE")]
    pub out: Option<PathBuf>,
}

/// The report's arguments.
#[derive(Debug, ClapArgs)]
pub struct ReportArgs {
    #[command(flatten)]
    pub selection: Selection,

    /// Where to write the page. Defaults to `<image>.report.html` beside the
    /// image's levels.
    #[arg(long, short = 'o', value_name = "FILE")]
    pub out: Option<PathBuf>,
}

pub fn run(verb: Verb) -> Result<()> {
    run_to(verb, &mut std::io::stdout().lock())
}

// GitHub #6329 -- the verb's output goes to a writer, so a test runs the
// real verb over level files on disk and reads what it printed.
/// [`run`], writing what the verb prints to `out`.
pub fn run_to(verb: Verb, out: &mut dyn std::io::Write) -> Result<()> {
    match verb {
        Verb::Table(a) => view(out, &a, |l| (Table::of(l).text(), json(&Table::of(l)))),
        Verb::Levels(a) => view(out, &a, |l| {
            (LevelMap::of(l).text(), json(&LevelMap::of(l)))
        }),
        Verb::Util(a) => view(out, &a, |l| {
            (Utilisation::of(l).text(), json(&Utilisation::of(l)))
        }),
        Verb::Chains(a) => {
            let only = |l: &Levels| match &a.chain {
                Some(c) => nros_rt_views::Chains::of(l).only(c),
                None => nros_rt_views::Chains::of(l),
            };
            if let Some(c) = &a.chain {
                let (levels, _) = load(&a.view.selection)?;
                let all = nros_rt_views::Chains::of(&levels);
                if all.analysed && !all.routes.iter().any(|r| &r.chain == c) {
                    bail!(
                        "`{c}` is not an event chain of `{}`; `nros rt chains {}` lists them",
                        levels.image,
                        levels.image
                    );
                }
            }
            view(out, &a.view, |l| (only(l).text(), json(&only(l))))
        }
        Verb::Sensitivity(a) => view(out, &a, |l| {
            let s = nros_rt_views::Sensitivity::of(l);
            (s.text(), json(&s))
        }),
        Verb::Compare(a) => compare(out, &a),
        Verb::Export(a) => export(out, &a),
        Verb::Report(a) => {
            let to = out;
            let (levels, dir) = load(&a.selection)?;
            let out = a
                .out
                .unwrap_or_else(|| dir.join(format!("{}.report.html", levels.image)));
            std::fs::write(&out, nros_rt_views::report_html(&levels))
                .wrap_err_with(|| format!("writing {}", out.display()))?;
            writeln!(to, "nros rt report: wrote {}", out.display())?;
            Ok(())
        }
    }
}

fn compare(out: &mut dyn std::io::Write, a: &CompareArgs) -> Result<()> {
    let (levels, _) = load(&a.view.selection)?;
    let text = std::fs::read_to_string(&a.observed)
        .wrap_err_with(|| format!("reading {}", a.observed.display()))?;
    let observed: serde_json::Value = serde_json::from_str(&text)
        .wrap_err_with(|| format!("{} is not JSON", a.observed.display()))?;
    let cmp = nros_rt_views::Compare::of(&levels, &observed)
        .map_err(|why| eyre!("nros rt compare: {}: {why}", a.observed.display()))?;
    write!(out, "{}", if a.view.json { json(&cmp) } else { cmp.text() })?;
    let above = above_bounds(&cmp);
    if !above.is_empty() {
        return Err(crate::diag::DiagExt::err(
            crate::diag::Diag::RtObservedAboveBound,
            format_args!(
                "{} observation(s) above a bound on `{}`:\n  {}",
                above.len(),
                levels.image,
                above.join("\n  ")
            ),
        ));
    }
    Ok(())
}

// GitHub #6329.
/// Each observation above its bound, in words.
fn above_bounds(cmp: &nros_rt_views::Compare) -> Vec<String> {
    cmp.above()
        .map(|(cb, c)| match c.what {
            "deadline" => format!(
                "{cb} missed its deadline {} time(s), and the analysis said it meets it",
                c.observed
            ),
            what => format!(
                "{cb}: the observed {what} time {} us is above its bound {} us",
                c.observed,
                c.bound_us.unwrap_or(0)
            ),
        })
        .collect()
}

// GitHub #6330.
fn export(out: &mut dyn std::io::Write, a: &ExportArgs) -> Result<()> {
    let (levels, _) = load(&a.selection)?;
    let text = match a.format {
        ExportFormat::Json => json(&nros_rt_views::export_json(&levels)),
        ExportFormat::Dot => nros_rt_views::export_dot(
            &levels,
            match a.graph {
                ExportGraph::Levels => nros_rt_views::Graph::Levels,
                ExportGraph::Topics => nros_rt_views::Graph::Topics,
                ExportGraph::Chains => nros_rt_views::Graph::Chains,
            },
        ),
        ExportFormat::Amalthea => nros_rt_views::export_amalthea(&levels),
    };
    match &a.out {
        Some(path) => {
            std::fs::write(path, text).wrap_err_with(|| format!("writing {}", path.display()))?;
            writeln!(out, "nros rt export: wrote {}", path.display())?;
        }
        None => write!(out, "{text}")?,
    }
    Ok(())
}

fn json<T: serde::Serialize>(v: &T) -> String {
    let mut s = serde_json::to_string_pretty(v).expect("a view always serialises");
    s.push('\n');
    s
}

fn view(
    out: &mut dyn std::io::Write,
    a: &ViewArgs,
    render: impl Fn(&Levels) -> (String, String),
) -> Result<()> {
    let (levels, _) = load(&a.selection)?;
    let (text, json) = render(&levels);
    write!(out, "{}", if a.json { json } else { text })?;
    Ok(())
}

/// The selected image's levels, and the directory they sit in.
fn load(sel: &Selection) -> Result<(Levels, PathBuf)> {
    if !sel.build_dir.is_dir() {
        bail!(
            "nros rt: there is no build directory at {}; build the image first",
            sel.build_dir.display()
        );
    }
    let files = rt_levels::find(&sel.build_dir, &Emit::ALL)?;
    let (image, dir) = select(&files, sel.image.as_deref(), &sel.build_dir)?;
    let of = |what: Emit| -> Result<(serde_json::Value, bool)> {
        let f = files
            .iter()
            .find(|f| f.image == image && f.what == what && f.path.parent() == Some(&dir))
            .ok_or_else(|| {
                eyre!(
                    "nros rt: {} has no {} level in {}; rebuild the image",
                    image,
                    what.name(),
                    dir.display()
                )
            })?;
        let text = std::fs::read_to_string(&f.path)
            .wrap_err_with(|| format!("reading {}", f.path.display()))?;
        let v = serde_json::from_str(&text)
            .wrap_err_with(|| format!("{} is not valid JSON", f.path.display()))?;
        Ok((v, f.stale))
    };
    let (tir, s1) = of(Emit::Tir)?;
    let (dirl, s2) = of(Emit::Dir)?;
    let (rir, s3) = of(Emit::Rir)?;
    let (report, s4) = of(Emit::Report)?;
    if s1 || s2 || s3 || s4 {
        eprintln!(
            "nros rt: note: the last run for {image} stopped before the real-time compiler \
             ran, so these levels are from an earlier run and may not describe the image as it is"
        );
    }
    let levels = Levels::from_files(&image, &tir, &dirl, &rir, &report)
        .map_err(|e| eyre!("nros rt: {}: {e}", dir.display()))?;
    Ok((levels, dir))
}

/// The one (image, directory) the selection names among the level files.
fn select(files: &[LevelFile], image: Option<&str>, root: &Path) -> Result<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for f in files {
        let key = (
            f.image.clone(),
            f.path.parent().unwrap_or(root).to_path_buf(),
        );
        if image.is_none_or(|i| i == f.image) && !found.contains(&key) {
            found.push(key);
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => match image {
            Some(i) => bail!(
                "nros rt: no levels of `{i}` under {}{}",
                root.display(),
                listing(files)
            ),
            None => bail!(
                "nros rt: no real-time levels under {}. Levels are written by every build \
                 whose entry derives its schedule from contracts on a CMake, Zephyr or \
                 system-bake road; an image built by `nros::main!` has none yet",
                root.display()
            ),
        },
        _ => bail!(
            "nros rt: levels of more than one image (or one image in more than one place) are \
             under {}; name one, or narrow `--build-dir`:{}",
            root.display(),
            found
                .iter()
                .map(|(i, d)| format!("\n  {i} in {}", d.display()))
                .collect::<String>()
        ),
    }
}

fn listing(files: &[LevelFile]) -> String {
    let mut names: Vec<&str> = files.iter().map(|f| f.image.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    if names.is_empty() {
        String::new()
    } else {
        format!("; images with levels: {}", names.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write the four levels of the bake fixture's golden copies as `image`
    /// into `dir`.
    fn put(dir: &Path, image: &str) {
        let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/rt-emit");
        std::fs::create_dir_all(dir).unwrap();
        for e in Emit::ALL {
            std::fs::copy(
                golden.join(format!("zephyr.{}.json", e.name())),
                dir.join(e.file_name(image)),
            )
            .unwrap();
        }
    }

    fn sel(root: &Path, image: Option<&str>) -> Selection {
        Selection {
            image: image.map(str::to_string),
            build_dir: root.to_path_buf(),
        }
    }

    #[test]
    fn the_one_image_with_levels_is_chosen_and_read() {
        let root = crate::test_support::scratch_dir("nros-rt-views-one");
        put(&root.join("a/nros/rt"), "zephyr");
        let (levels, dir) = load(&sel(&root, None)).unwrap();
        assert_eq!(levels.image, "zephyr");
        assert!(dir.ends_with("a/nros/rt"));
        assert_eq!(Table::of(&levels).rows.len(), 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn two_images_need_a_name_and_a_wrong_name_lists_them() {
        let root = crate::test_support::scratch_dir("nros-rt-views-two");
        put(&root.join("a/nros/rt"), "one");
        put(&root.join("b/nros/rt"), "two");
        let e = load(&sel(&root, None)).unwrap_err().to_string();
        assert!(e.contains("more than one image"), "{e}");
        assert!(load(&sel(&root, Some("two"))).is_ok());
        let e = load(&sel(&root, Some("three"))).unwrap_err().to_string();
        assert!(e.contains("images with levels: one, two"), "{e}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Levels an older nros left in the build dir are a different format:
    /// refused, saying to rebuild, never read as if they were current.
    #[test]
    fn a_level_an_older_nros_wrote_is_refused_with_a_rebuild_hint() {
        assert_eq!(
            nros_rt_views::LEVELS_VERSION,
            u64::from(nros_rt_driver::SCHEMA_VERSION),
            "the views read the format the compiler writes"
        );
        let root = crate::test_support::scratch_dir("nros-rt-views-old");
        let rt = root.join("a/nros/rt");
        put(&rt, "zephyr");
        let path = rt.join("zephyr.report.json");
        let mut old: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        old["version"] = 1.into();
        std::fs::write(&path, old.to_string()).unwrap();
        let e = load(&sel(&root, None)).unwrap_err().to_string();
        assert!(e.contains("format 1"), "{e}");
        assert!(e.contains("rebuild the image"), "{e}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_level_names_the_level_and_says_to_rebuild() {
        let root = crate::test_support::scratch_dir("nros-rt-views-missing");
        let rt = root.join("a/nros/rt");
        put(&rt, "zephyr");
        std::fs::remove_file(rt.join("zephyr.rir.json")).unwrap();
        let e = load(&sel(&root, None)).unwrap_err().to_string();
        assert!(e.contains("no rir level"), "{e}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_report_is_written_beside_the_levels_by_default() {
        let root = crate::test_support::scratch_dir("nros-rt-views-report");
        let rt = root.join("a/nros/rt");
        put(&rt, "zephyr");
        run(Verb::Report(ReportArgs {
            selection: sel(&root, None),
            out: None,
        }))
        .unwrap();
        let html = std::fs::read_to_string(rt.join("zephyr.report.html")).unwrap();
        assert!(html.contains("Response-time table"));
        // The page is not a level: the finder still sees four files.
        assert_eq!(rt_levels::find(&root, &Emit::ALL).unwrap().len(), 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    // GitHub #6329 -- RFC-0151 M5 acceptance: a planted observation above a
    // bound is an error, naming the callback; one within it is not.
    #[test]
    fn an_observation_above_a_bound_is_an_error() {
        let root = crate::test_support::scratch_dir("nros-rt-compare");
        let dir = root.join("a/nros/rt");
        put(&dir, "zephyr");
        // The golden image states no C, so no callback has a bound: give the
        // first one a met verdict with R = 1000 us.
        let report = dir.join(Emit::Report.file_name("zephyr"));
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
        let first = &mut v["report"]["rta"][0]["verdicts"][0];
        let cb = first["callback"].as_str().unwrap().to_string();
        first["outcome"] = serde_json::json!({"kind": "meets", "r_us": 1000});
        std::fs::write(&report, serde_json::to_string(&v).unwrap()).unwrap();
        let observed = |r_us: u64| {
            let f = root.join(format!("observed-{r_us}.json"));
            std::fs::write(
                &f,
                serde_json::json!({
                    "schema": "nros.rt.observed/1",
                    "run": {"image": "zephyr", "commit": "c", "source": "counters"},
                    "callbacks": [{"callback": cb, "jobs": 50, "max_response_us": r_us, "response_from": {"name": "release", "value": 2}}],
                })
                .to_string(),
            )
            .unwrap();
            CompareArgs {
                observed: f,
                view: ViewArgs {
                    selection: sel(&root, None),
                    json: false,
                },
            }
        };
        compare(&mut std::io::sink(), &observed(1000))
            .expect("an observation at the bound is within it");
        compare(&mut std::io::sink(), &observed(1001))
            .expect("1 us over is the rounding, not a miss");
        let err = format!(
            "{:#}",
            compare(&mut std::io::sink(), &observed(1002)).expect_err("above its bound")
        );
        assert!(err.contains("NROS-0066"), "{err}");
        assert!(
            err.contains(&format!(
                "{cb}: the observed response time 1002 us is above its bound 1000 us"
            )),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    // GitHub #6330 -- the export, on the bake fixture's real levels.
    #[test]
    fn the_export_writes_each_format_of_a_real_image() {
        let root = crate::test_support::scratch_dir("nros-rt-export");
        put(&root.join("a/nros/rt"), "zephyr");
        let run = |format, graph, name: &str| {
            let out = root.join(name);
            export(
                &mut std::io::sink(),
                &ExportArgs {
                    selection: sel(&root, None),
                    format,
                    graph,
                    out: Some(out.clone()),
                },
            )
            .unwrap();
            std::fs::read_to_string(out).unwrap()
        };
        let j: serde_json::Value =
            serde_json::from_str(&run(ExportFormat::Json, ExportGraph::Levels, "x.json")).unwrap();
        assert_eq!(j["schema"], "nros-rt-export");
        assert_eq!(j["image"], "zephyr");
        let dot = run(ExportFormat::Dot, ExportGraph::Levels, "x.dot");
        assert!(dot.starts_with("digraph \"zephyr levels\""), "{dot}");
        assert!(dot.contains("/mrm_emergency_stop_operator/"), "{dot}");
        let am = run(ExportFormat::Amalthea, ExportGraph::Levels, "x.amxmi");
        assert!(am.contains(nros_rt_views::AMALTHEA_NS), "{am}");
        assert!(
            am.contains("<runnables name=\"/mrm_emergency_stop_operator/"),
            "{am}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
