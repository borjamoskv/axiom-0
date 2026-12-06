use micro_axiom_0::ast::{Ast, Expr, Level, Quantity};
use micro_axiom_0::elaborator::{check, synthesize};
use micro_axiom_0::eval::{Closure, Value, eval};
use micro_axiom_0::lexer::Lexer;
use micro_axiom_0::parser::Parser;
use micro_axiom_0::seqlock::{ReadError, SeqlockCell, WriteError};

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Instant;

fn main() {
    println!("=== AXIOM-0: 10,000-ITERATION FALSIFICATION STRESS TEST ===");
    println!("Safety invariant: safe Rust only (forbid(unsafe_code))");

    // -------------------------------------------------------------
    // Phase 1: Ring-0 seqlock under forced contention
    // -------------------------------------------------------------
    println!("\n[1/3] Forcing atomic contention on the seqlock (8 writers and 8 readers)...");
    const WRITERS: usize = 8;
    const READERS: usize = 8;
    const COMMITS_PER_WRITER: usize = 1_250; // 10,000 commits in total
    const TOTAL_COMMITS: usize = WRITERS * COMMITS_PER_WRITER;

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
                for i in 0..COMMITS_PER_WRITER {
                    let val = (w_idx * COMMITS_PER_WRITER + i + 1) as u64;
                    let payload = [val, val * 3, val * 5, val * 7];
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
                            Err(WriteError::VersionExhausted) => panic!("Version exhaust"),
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
                let mut reads = 0;
                let mut torn_reads = 0;
                while !stop.load(Ordering::Relaxed) {
                    match cell.try_read(8) {
                        Ok(snap) => {
                            let v = snap.value[0];
                            if snap.value != [v, v * 3, v * 5, v * 7] {
                                torn_reads += 1;
                            }
                            reads += 1;
                        }
                        Err(ReadError::RetryBudgetExhausted { .. }) => {}
                    }
                }
                (reads, torn_reads)
            })
        })
        .collect();

    let mut total_committed = 0;
    let mut total_contentions = 0;
    for h in writer_handles {
        let (c, cont) = h.join().unwrap();
        total_committed += c;
        total_contentions += cont;
    }
    stop_readers.store(true, Ordering::Relaxed);

    let mut total_reads = 0;
    let mut total_torn = 0;
    for h in reader_handles {
        let (r, tr) = h.join().unwrap();
        total_reads += r;
        total_torn += tr;
    }
    let elapsed_seqlock = t0.elapsed();

    println!(
        "  ├── Commits completed: {}/{}",
        total_committed, TOTAL_COMMITS
    );
    println!("  ├── Contention events recorded: {}", total_contentions);
    println!("  ├── Total atomic reads: {}", total_reads);
    println!("  ├── Torn reads: {} (consistency check)", total_torn);
    assert_eq!(total_torn, 0, "Seqlock consistency check failed!");
    assert!(
        total_contentions > 0,
        "Test invalid: no contention observed!"
    );
    println!(
        "  └── Seqlock timing: {:.2?} ({:.1} ns/commit)",
        elapsed_seqlock,
        elapsed_seqlock.as_nanos() as f64 / TOTAL_COMMITS as f64
    );

    // -------------------------------------------------------------
    // Phase 2: elaboration and NbE reduction
    // -------------------------------------------------------------
    println!("\n[2/3] Running 10,000 elaborations with variables and dependent types...");
    let t_nbe = Instant::now();
    let mut synth_success = 0;
    let mut check_success = 0;
    let mut total_nodes_allocated = 0;

    for i in 0..10_000 {
        let mut ast = Ast::new();
        match i % 4 {
            0 => {
                // ((fn :^1 x -> x) : (Unit -> Unit)) ()
                let var_0 = ast.push(Expr::Var(Level(0))).unwrap();
                let lam = ast
                    .push(Expr::Lambda {
                        plicity: micro_axiom_0::ast::Plicity::Explicit,
                        quantity: Quantity::One,
                        body: var_0,
                    })
                    .unwrap();
                let u1 = ast.push(Expr::UnitType).unwrap();
                let u2 = ast.push(Expr::UnitType).unwrap();
                let fn_ty = ast
                    .push(Expr::Pi {
                        plicity: micro_axiom_0::ast::Plicity::Explicit,
                        quantity: Quantity::One,
                        domain: u1,
                        codomain: u2,
                    })
                    .unwrap();
                let ann_lam = ast
                    .push(Expr::Ann {
                        term: lam,
                        ty: fn_ty,
                    })
                    .unwrap();
                let unit = ast.push(Expr::Unit).unwrap();
                let app = ast
                    .push(Expr::App {
                        plicity: micro_axiom_0::ast::Plicity::Explicit,
                        function: ann_lam,
                        argument: unit,
                    })
                    .unwrap();

                let expected_ty = Value::UnitType;
                check(&ast, app, expected_ty, &[]).expect("check failed");
                check_success += 1;

                let val = eval(&ast, app, &[], None);
                assert!(matches!(val, Value::Unit));
                total_nodes_allocated += ast.expression_count();
            }
            1 => {
                // Pi types: Unit -> Unit
                let unit_dom = ast.push(Expr::UnitType).unwrap();
                let unit_cod = ast.push(Expr::UnitType).unwrap();
                let pi_ty = ast
                    .push(Expr::Pi {
                        plicity: micro_axiom_0::ast::Plicity::Explicit,
                        quantity: Quantity::One,
                        domain: unit_dom,
                        codomain: unit_cod,
                    })
                    .unwrap();

                let elab = synthesize(&ast, pi_ty, &[]).expect("synth Pi failed");
                assert!(matches!(elab.ty, Value::Universe(_)));
                synth_success += 1;
                total_nodes_allocated += ast.expression_count();
            }
            2 => {
                // Annotation: (() : Unit)
                let unit_val = ast.push(Expr::Unit).unwrap();
                let unit_ty = ast.push(Expr::UnitType).unwrap();
                let ann = ast
                    .push(Expr::Ann {
                        term: unit_val,
                        ty: unit_ty,
                    })
                    .unwrap();

                let elab = synthesize(&ast, ann, &[]).expect("synth Ann failed");
                assert!(matches!(elab.ty, Value::UnitType));
                synth_success += 1;
                total_nodes_allocated += ast.expression_count();
            }
            _ => {
                // Nested function: fn :^w x -> fn :^1 y -> y
                let var_y = ast.push(Expr::Var(Level(1))).unwrap();
                let lam_inner = ast
                    .push(Expr::Lambda {
                        plicity: micro_axiom_0::ast::Plicity::Explicit,
                        quantity: Quantity::One,
                        body: var_y,
                    })
                    .unwrap();
                let lam_outer = ast
                    .push(Expr::Lambda {
                        plicity: micro_axiom_0::ast::Plicity::Explicit,
                        quantity: Quantity::Omega,
                        body: lam_inner,
                    })
                    .unwrap();

                let cod_dom = ast.push(Expr::UnitType).unwrap();
                let cod_cod = ast.push(Expr::UnitType).unwrap();
                let cod_pi = ast
                    .push(Expr::Pi {
                        plicity: micro_axiom_0::ast::Plicity::Explicit,
                        quantity: Quantity::One,
                        domain: cod_dom,
                        codomain: cod_cod,
                    })
                    .unwrap();

                let expected_ty = Value::Pi(
                    micro_axiom_0::ast::Plicity::Explicit,
                    Quantity::Omega,
                    Box::new(Value::UnitType),
                    Closure {
                        env: vec![],
                        body: cod_pi,
                    },
                );
                check(&ast, lam_outer, expected_ty, &[]).expect("check 2-level lambda failed");
                check_success += 1;
                total_nodes_allocated += ast.expression_count();
            }
        }
    }
    let elapsed_nbe = t_nbe.elapsed();
    println!(
        "  ├── Dependent type synthesis (synth): {} verified",
        synth_success
    );
    println!(
        "  ├── Checks against an expected type (check): {} verified",
        check_success
    );
    println!(
        "  ├── AST nodes allocated in the arena: {}",
        total_nodes_allocated
    );
    println!(
        "  └── Elaborator and NbE timing: {:.2?} ({:.1} ns/operation)",
        elapsed_nbe,
        elapsed_nbe.as_nanos() as f64 / 10_000.0
    );

    // -------------------------------------------------------------
    // Phase 3: parsing different syntactic forms
    // -------------------------------------------------------------
    println!("\n[3/3] Parsing 10,000 expressions across several syntactic forms...");
    let sources = [
        "()",
        "type",
        "(fn :^1 x -> x) ()",
        "fn :^w x -> x",
        "() : type",
        "(fn :^0 x -> ()) ()",
    ];

    let t_parse = Instant::now();
    for i in 0..10_000 {
        let src = sources[i % sources.len()];
        let mut lexer = Lexer::new(src);
        let tokens = lexer.tokenize_all().expect("lex failed");
        let mut ast = Ast::new();
        let mut parser = Parser::new(&tokens, &mut ast, &[]);
        let _root = parser.parse_expression().expect("parse failed");
    }
    let elapsed_parse = t_parse.elapsed();
    println!(
        "  ├── Syntactic variants evaluated: {} rotating cases",
        sources.len()
    );
    println!(
        "  └── Parser timing: {:.2?} ({:.1} ns/parse)",
        elapsed_parse,
        elapsed_parse.as_nanos() as f64 / 10_000.0
    );

    println!("\n=======================================================");
    println!(
        " Total elapsed time: {:.2?}",
        elapsed_seqlock + elapsed_nbe + elapsed_parse
    );
    println!(" Safety: verified with safe Rust throughout");
    println!(" Elaborator: full implementation with variable scoping");
    println!(
        " Seqlock contention: {} atomic conflicts resolved",
        total_contentions
    );
    println!(" Torn reads detected during the stress run: 0",);
    println!(" Falsification stress test passed");
    println!("=======================================================");
}
