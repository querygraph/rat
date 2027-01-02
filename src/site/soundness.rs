//! Show the model claims and JVM test results separately, including the record of later checks.
use super::{View, e, page, row};
use crate::den::Folder;
use crate::proofs::Proofs;
use crate::shelf::{self, Language};
use crate::soundness::{Release, Report, Soundness, path};
use crate::{count, util};
use anyhow::{Context, Result};

pub(super) fn summary(report: &Report) -> String {
    let tests = if report.tests == 1 { "case" } else { "cases" };
    format!("{} · {} test {tests}", count(report.claims.len(), "model theorem"), report.tests)
}

fn release(folder: &Folder, name: &str, r: &Release, proofs: &Proofs) -> Result<String> {
    let report = shelf::read_report::<Soundness>(folder, &r.report)?;
    let version = r.version.to_string();
    let mut body = format!("<h2>{version} <small>{}</small></h2>\n", util::date(r.published));
    if let Some(reason) = &r.yanked {
        body += &format!("<p class=\"no\">Yanked · {}</p>\n", e(reason));
    } else {
        body += &format!("<pre>rat soundness fetch soundness:{} --version {version} --out {}</pre>\n", e(name), e(name));
    }
    let origin = if r.origin.starts_with("https://") { format!("<a rel=\"nofollow\" href=\"{0}\">{0}</a>", e(&r.origin)) } else { e(&r.origin) };
    body += &format!(
        "<dl><dt>Soundness module</dt><dd><code>{}</code></dd><dt>Source</dt><dd>{origin}</dd><dt>Licence</dt><dd>{}</dd>\
         <dt>Compiler</dt><dd>{}</dd><dt>Checker</dt><dd>{}</dd>\
         <dt>At release</dt><dd><a href=\"/{}\">{}</a></dd></dl>\n",
        e(&r.module),
        e(&r.license),
        e(&report.built_with),
        e(&report.checker),
        shelf::report_path::<Soundness>(&r.report),
        summary(&report)
    );
    if !report.claims.is_empty() {
        body += "<h3>Model theorems at release</h3>\n<ul>\n";
        for claim in &report.claims {
            body += &format!(
                "<li><a href=\"/{}\"><code>{}</code></a><p>{}</p><p class=\"note\">Scope · {}</p></li>\n",
                e(&path(name, &r.version, &claim.evidence)),
                e(&claim.name),
                e(&claim.statement),
                e(&claim.scope)
            );
        }
        body += "</ul>\n";
    }
    let mut again = String::new();
    for c in proofs.counted(&Soundness::in_counts(name), &version).rev() {
        let result = match &c.report {
            Some(hash) => {
                format!("<a href=\"/{}\">{}</a>", shelf::report_path::<Soundness>(hash), summary(&shelf::read_report::<Soundness>(folder, hash)?))
            }
            None => format!("<span class=\"no\">Failed · {}</span>", e(&c.why)),
        };
        again += &format!("<li>{} · {} · {} · {result}</li>\n", c.when(), e(&c.compiler), e(&c.on));
    }
    if !again.is_empty() {
        body += &format!("<h3>Rechecks</h3>\n<ul class=\"checks\">{again}</ul>\n");
    }
    body += "<h3>Release files</h3>\n<ul>\n";
    for (file, hash) in &r.files {
        body += &format!(
            "<li><a href=\"/{}\" download><code>{}</code></a><p class=\"hash\">sha256 {}</p></li>\n",
            e(&path(name, &r.version, file)),
            e(file),
            e(hash)
        );
    }
    Ok(body + "</ul>\n")
}

/// Write each module's page and the shelf index. Return a preview for the den's home page.
pub(super) fn pages(folder: &Folder, proofs: &Proofs, view: View, names: &[String]) -> Result<(String, usize)> {
    if names.is_empty() {
        return Ok((String::new(), 0));
    }
    let mut list = String::new();
    let mut preview = String::new();
    for (i, name) in names.iter().enumerate() {
        let index = shelf::index::<Soundness>(folder, name)?.context("missing Soundness index")?;
        let top = shelf::best(&index).or(index.versions.last()).context("empty Soundness index")?;
        let version = top.version.to_string();
        let link = format!("/soundness/p/{name}.html");
        let id = Soundness::in_counts(name);
        let note = if top.yanked.is_some() {
            "All releases yanked".into()
        } else if let Some(c) = proofs.counted(&id, &version).next_back().filter(|c| c.report.is_none()) {
            format!("<span class=\"no\">Latest check failed · {}</span>", e(&c.why))
        } else {
            summary(&shelf::newest::<Soundness>(folder, proofs, name, top)?.0)
        };
        let item = row(&link, "", &id, &version, &top.description, &note);
        list += &item;
        if i < 3 {
            preview += &item;
        }
        let mut body = format!(
            "<p><a href=\"/soundness/index.html\">Moxies</a></p><h1>{}</h1>\n<p class=\"lead\">{}</p>\n\
             <pre>rat info {}</pre>\n<p>Each theorem covers its stated model. The test count describes runs against the implementation.</p>\n",
            e(name),
            e(&top.description),
            e(&id)
        );
        for r in index.versions.iter().rev() {
            body += &release(folder, name, r, proofs)?;
        }
        let html = page(view, &format!("{id} · den.rattle.fast"), &top.description, &body);
        util::write(&folder.0.join(&link[1..]), html.as_bytes())?;
    }
    let body = format!(
        "<h1>Moxies</h1>\n<p class=\"lead\">A moxie is a Soundness module in the den. Open one for its source, downloads and evidence.</p>\n\
         <p>Model theorems cover specific claims. Test counts refer to cases run against the implementation.</p>\n<ul class=\"list\">{list}</ul>"
    );
    let html = page(view, "Moxies · den.rattle.fast", "Moxies from Soundness, model theorems and test results", &body);
    util::write(&folder.0.join("soundness/index.html"), html.as_bytes())?;
    let section = format!(
        "\n<section id=\"soundness\"><h2>Moxies</h2>\n\
         <p>Moxies are Soundness modules. Each links to its release files, model theorems and test results.</p><ul class=\"list\">{preview}</ul>\n\
         <p><a href=\"/soundness/index.html\">Browse all moxies</a></p></section>"
    );
    Ok((section, names.len() + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_pages_link_the_claim_and_distinguish_tests_from_proofs() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = Folder(temp.path().join("den"));
        let from = temp.path().join("input");
        let html = |at: &str| std::fs::read_to_string(folder.0.join(at));
        let data = b"test fixture";
        util::write(&from.join("files/Proof.lean"), data)?;
        let report = serde_json::json!({
            "format":"rat-soundness-1", "name":"example-core", "version":"1.0.0", "module":"example/core",
            "origin":"https://example.org/source", "license":"Apache-2.0", "description":"A & B",
            "compiler":"Proscala 1", "checker":"Lean 4", "files":{"Proof.lean":util::sha256(data)},
            "tests":4, "claims":[{"name":"bounds", "statement":"x < y", "scope":"model only", "evidence":"Proof.lean"}]
        });
        util::write(&from.join("report.json"), &serde_json::to_vec(&report)?)?;
        shelf::take::<Soundness>(&folder, &from, &[])?;
        shelf::recount::<Soundness>(&folder, &from)?;
        crate::site::write(&folder)?;
        assert!(html("index.html")?.contains("href=\"/soundness/index.html\""));
        assert!(html("soundness/index.html")?.contains("href=\"/soundness/p/example-core.html\""));
        assert!(html("index.html")?.contains("<h2>Moxies</h2>"));
        assert!(html("soundness/index.html")?.contains("<h1>Moxies</h1>"));
        let detail = html("soundness/p/example-core.html")?;
        assert!(detail.contains(">Moxies</a>"));
        assert!(detail.contains("A &amp; B") && detail.contains("x &lt; y"));
        assert!(detail.contains("1 model theorem · 4 test cases") && detail.contains("model only"));
        assert!(detail.contains("href=\"/soundness/pkg/example-core/1.0.0/Proof.lean\"") && detail.contains("Rechecks"));
        Ok(())
    }
}
