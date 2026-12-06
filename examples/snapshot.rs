use micro_axiom_0::seqlock::SeqlockCell;
use std::{error::Error, process::ExitCode};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Example failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    // Each read gets at most eight attempts. The caller does not retry.
    const READ_BUDGET: usize = 8;
    let cell = SeqlockCell::<usize, 2>::new([10, 20]);
    let initial = cell.try_read(READ_BUDGET)?;
    println!(
        "Initial: value={:?}; version={}; attempts={}",
        initial.value, initial.version, initial.attempts,
    );

    // Writing replaces the entire value and returns the published version.
    // Propagate contention or version exhaustion to the caller.
    let version = cell.try_write([21, 42])?;
    println!("Published update at version {version}");

    let snapshot = cell.try_read(READ_BUDGET)?;
    println!(
        "Updated: value={:?}; version={}; attempts={}",
        snapshot.value, snapshot.version, snapshot.attempts,
    );

    // A zero budget deterministically produces a read error.
    // The application chooses how to handle it. This example prints it.
    match cell.try_read(0) {
        Err(error) => println!("Read with zero attempt budget: {error}"),
        Ok(_) => return Err("a read with zero attempt budget must fail".into()),
    }
    Ok(())
}
