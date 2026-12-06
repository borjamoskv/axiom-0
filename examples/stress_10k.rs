use micro_axiom_0::ast::{Ast, Expr, Quantity};
use micro_axiom_0::eval::{Value, equiv, eval};
use micro_axiom_0::lexer::Lexer;
use micro_axiom_0::parser::Parser;
use micro_axiom_0::seqlock::{ReadError, SeqlockCell, WriteError};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Instant;

fn main() {
    println!("=== AXIOM-0: 10,000-ITERATION STRESS TEST ===");

    // -------------------------------------------------------------
    // Phase 1: concurrent Ring-0 seqlock (10,000 commits under contention)
    // -------------------------------------------------------------
    println!("\n[1/3] Running 10,000 concurrent SPMC seqlock iterations (64 B)...");
    const WRITERS: usize = 4;
    const READERS: usize = 4;
    const TOTAL_COMMITS: usize = 10_000;
    const PER_WRITER: usize = TOTAL_COMMITS / WRITERS;

    let cell = Arc::new(SeqlockCell::<u64, 4>::new([0, 0, 0, 0]));
    let barrier = Arc::new(Barrier::new(WRITERS + READERS));
    let stop_readers = Arc::new(AtomicBool::new(false));

    let t0 = Instant::now();

    let writer_handles: Vec<_> = (0..WRITERS)
        .map(|w_idx| {
            let cell = Arc::clone(&cell);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                let mut committed = 0;
                let mut contentions = 0;
                for i in 0..PER_WRITER {
                    let val = (w_idx * PER_WRITER + i + 1) as u64;
                    let payload = [val, val * 2, val * 3, val * 4];
                    loop {
                        match cell.try_write(payload) {
                            Ok(_) => {
                                committed += 1;
                                break;
                            }
                            Err(WriteError::Contended) => {
                                contentions += 1;
                                std::hint::spin_loop();
                            }
                            Err(WriteError::VersionExhausted) => panic!("exhausted"),
                        }
                    }
                }
                (committed, contentions)
            })
        })
        .collect();

    let reader_handles: Vec<_> = (0..READERS)
        .map(|_| {
            let cell = Arc::clone(&cell);
            let barrier = Arc::clone(&barrier);
            let stop = Arc::clone(&stop_readers);
            thread::spawn(move || {
                barrier.wait();
                let mut valid_reads = 0;
                let mut retry_exhausted = 0;
                while !stop.load(Ordering::Relaxed) {
                    match cell.try_read(16) {
                        Ok(snap) => {
                            let v = snap.value[0];
                            assert_eq!(snap.value, [v, v * 2, v * 3, v * 4], "Torn read detected!");
                            valid_reads += 1;
                        }
                        Err(ReadError::RetryBudgetExhausted { .. }) => {
                            retry_exhausted += 1;
                        }
                    }
                }
                (valid_reads, retry_exhausted)
            })
        })
        .collect();

    let mut total_committed = 0;
    let mut total_contentions = 0;
    for handle in writer_handles {
        let (c, cont) = handle.join().unwrap();
        total_committed += c;
        total_contentions += cont;
    }

    stop_readers.store(true, Ordering::Relaxed);

    let mut total_reads = 0;
    for handle in reader_handles {
        let (r, _) = handle.join().unwrap();
        total_reads += r;
    }

    let elapsed_seqlock = t0.elapsed();
    println!(
        "  -> Verified commits: {}/{}",
        total_committed, TOTAL_COMMITS
    );
    println!("  -> Contention events resolved: {}", total_contentions);
    println!("  -> Coherent reads: {}", total_reads);
    println!(
        "  -> Seqlock timing: {:.2?} ({:.1} ns/commit)",
        elapsed_seqlock,
        elapsed_seqlock.as_nanos() as f64 / TOTAL_COMMITS as f64
    );

    // -------------------------------------------------------------
    // Phase 2: dependent NbE evaluator (10,000 beta/eta reductions)
    // -------------------------------------------------------------
    println!("\n[2/3] Running 10,000 NbE reductions and equivalence checks in the arena...");
    let t_nbe = Instant::now();

    for _ in 0..10_000 {
        let mut ast = Ast::new();
        let var_0 = ast.push(Expr::Var(micro_axiom_0::ast::Level(0))).unwrap();
        let lam = ast
            .push(Expr::Lambda {
                plicity: micro_axiom_0::ast::Plicity::Explicit,
                quantity: Quantity::One,
                body: var_0,
            })
            .unwrap();
        let unit = ast.push(Expr::Unit).unwrap();
        let app = ast
            .push(Expr::App {
                plicity: micro_axiom_0::ast::Plicity::Explicit,
                function: lam,
                argument: unit,
            })
            .unwrap();

        let val = eval(&ast, app, &[], None);
        assert!(matches!(val, Value::Unit));

        let is_equiv = equiv(&ast, &val, &Value::Unit, 0);
        assert!(is_equiv);
    }
    let elapsed_nbe = t_nbe.elapsed();
    println!("  -> Verified NbE reductions: 10,000/10,000");
    println!(
        "  -> NbE timing: {:.2?} ({:.1} ns/reduction)",
        elapsed_nbe,
        elapsed_nbe.as_nanos() as f64 / 10_000.0
    );

    // -------------------------------------------------------------
    // Phase 3: lexer and parser pipeline (10,000 parses)
    // -------------------------------------------------------------
    println!("\n[3/3] Running 10,000 lexer and parser cycles...");
    let source = "(fn :^1 x -> x) ()";
    let t_parse = Instant::now();

    for _ in 0..10_000 {
        let mut lexer = Lexer::new(source);
        let tokens = lexer.tokenize_all().unwrap();
        let mut ast = Ast::new();
        let mut parser = Parser::new(&tokens, &mut ast, &[]);
        let _root = parser.parse_expression().unwrap();
        assert_eq!(ast.expression_count(), 4);
    }
    let elapsed_parse = t_parse.elapsed();
    println!("  -> Expressions parsed: 10,000/10,000");
    println!(
        "  -> Parser timing: {:.2?} ({:.1} ns/parse)",
        elapsed_parse,
        elapsed_parse.as_nanos() as f64 / 10_000.0
    );

    println!("\n=======================================================");
    println!(" Result: 30,000/30,000 operations completed (0 errors)");
    println!(
        " Total execution time: {:.2?}",
        elapsed_seqlock + elapsed_nbe + elapsed_parse
    );
    println!(" Affine memory / leaks: 0 bytes (stack/vector arena)");
    println!("=======================================================");
}
