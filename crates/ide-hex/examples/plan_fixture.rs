//! Prints the planner's answer for a `mix.exs` (development aid).
//!
//! Usage: `cargo run -p ide-hex --example plan_fixture -- path/to/mix.exs package "~> 1.0" [only] [runtime=false]`

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&a[1]).expect("read mix.exs");
    let mut req = ide_hex::AddRequest::new(a[2].clone(), a[3].clone());
    if let Some(o) = a.get(4).filter(|o| !o.is_empty()) {
        req.only = o.split(',').map(str::to_owned).collect();
    }
    req.runtime = a.get(5).is_none_or(|r| r != "runtime=false");
    match ide_hex::plan_add(&text, &req) {
        Ok(ide_hex::PlanOutcome::Edit(p)) => {
            println!("EDIT {:?} {:?}", p.placement, p.edits);
            println!(
                "--- before (line {})\n{}\n--- after\n{}",
                p.preview.first_line + 1,
                p.preview.before,
                p.preview.after
            );
        }
        other => println!("{other:#?}"),
    }
}
