use std::path::Path;

use crate::fail::Result;
use crate::revision::Revision;
use crate::source::Source;
use crate::tree;

pub fn run(
    path: &Path,
    depth: Option<usize>,
    kinds: Option<&str>,
    pretty: bool,
    revision: Option<&Revision>,
) -> Result<()> {
    let src = Source::load_at(path, revision)?;
    let filter: Option<Vec<&str>> = kinds.map(|k| {
        k.split(',')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .collect()
    });

    let mut out = String::new();
    out.push_str(&format!("{} @{}\n", src.path.display(), src.hash));

    tree::walk(
        src.tree.root_node(),
        src.bytes(),
        src.lang,
        depth,
        &mut |entry, _| {
            if let Some(filter) = &filter
                && !filter.contains(&entry.label)
            {
                return;
            }
            out.push_str(&entry.render(pretty));
            out.push('\n');
        },
    );

    let errors = src.error_count();
    if errors > 0 {
        out.push_str(&format!("!errors: {errors}\n"));
    }

    print!("{out}");
    Ok(())
}
