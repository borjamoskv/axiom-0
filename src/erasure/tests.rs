use super::*;
use crate::ast::{Ast, Expr, Level, Plicity, Quantity};
#[cfg(feature = "std")]
use crate::elaborator::Checker;
use crate::elaborator::synthesize;
use crate::eval::{Value, eval};
#[cfg(feature = "std")]
use crate::turbine::TurbineEngine;

fn assert_closed_erasure(
    source: &str,
    expected_value: Value,
    expected_runtime: RuntimeTerm,
) -> RuntimeTerm {
    let tokens = crate::lexer::Lexer::new(source).tokenize_all().unwrap();
    let mut ast = Ast::new();
    let root = crate::parser::Parser::new(&tokens, &mut ast, &[])
        .parse_expression()
        .unwrap();
    synthesize(&ast, root, &[]).unwrap();
    assert_eq!(eval(&ast, root, &[], None), expected_value, "{source}");
    let erased = erase_expression(&ast, root).unwrap();
    assert_eq!(eval_runtime(&erased, &[]), expected_runtime, "{source}");
    erased
}

fn assert_runtime_projection_resumes(source: &str, argument: RuntimeTerm, expected: RuntimeTerm) {
    let tokens = crate::lexer::Lexer::new(source).tokenize_all().unwrap();
    let mut ast = Ast::new();
    let root = crate::parser::Parser::new(&tokens, &mut ast, &[])
        .parse_expression()
        .unwrap();
    synthesize(&ast, root, &[]).unwrap();
    let erased = erase_expression(&ast, root).unwrap();
    let RuntimeTerm::Lam(body) = &erased else {
        panic!("expected a retained runtime parameter: {erased:?}");
    };

    // Applying the checked function directly is the control. Evaluating its
    // open body before supplying the same argument must preserve the result.
    let applied = RuntimeTerm::App(Box::new(erased.clone()), Box::new(argument.clone()));
    assert_eq!(eval_runtime(&applied, &[]), expected, "{source}");
    let suspended = eval_runtime(body, &[]);
    assert_eq!(eval_runtime(&suspended, &[argument]), expected, "{source}");
}

#[test]
fn runtime_stuck_first_projection_resumes() {
    assert_runtime_projection_resumes(
        "((fn p -> p.1) : fn (p : sigma (n : Nat) * Nat) -> Nat)",
        RuntimeTerm::Pair(Box::new(RuntimeTerm::Nat(3)), Box::new(RuntimeTerm::Nat(7))),
        RuntimeTerm::Nat(3),
    );
}

#[test]
fn runtime_stuck_second_projection_resumes() {
    assert_runtime_projection_resumes(
        "((fn p -> p.2) : fn (p : sigma (n : Nat) * Nat) -> Nat)",
        RuntimeTerm::Pair(Box::new(RuntimeTerm::Nat(3)), Box::new(RuntimeTerm::Nat(7))),
        RuntimeTerm::Nat(7),
    );
}

#[test]
fn runtime_stuck_nested_projection_resumes() {
    assert_runtime_projection_resumes(
        "((fn p -> p.2.1) : fn (p : sigma (n : Nat) * (sigma (m : Nat) * Nat)) -> Nat)",
        RuntimeTerm::Pair(
            Box::new(RuntimeTerm::Nat(3)),
            Box::new(RuntimeTerm::Pair(
                Box::new(RuntimeTerm::Nat(7)),
                Box::new(RuntimeTerm::Nat(11)),
            )),
        ),
        RuntimeTerm::Nat(7),
    );
}

#[test]
fn runtime_stuck_projection_of_application_resumes() {
    assert_runtime_projection_resumes(
        "((fn f -> (f Z).2) : fn (f : fn (n : Nat) -> (sigma (m : Nat) * Nat)) -> Nat)",
        RuntimeTerm::Closure(
            Box::new(RuntimeTerm::Pair(
                Box::new(RuntimeTerm::Nat(3)),
                Box::new(RuntimeTerm::Nat(7)),
            )),
            Vec::new(),
        ),
        RuntimeTerm::Nat(7),
    );
}

#[test]
fn runtime_stuck_projection_of_branch_resumes() {
    assert_runtime_projection_resumes(
        "((fn p -> (if p.1 then p.2 else p.2).1) : fn (p : sigma (b : Bool) * (sigma (n : Nat) * Nat)) -> Nat)",
        RuntimeTerm::Pair(
            Box::new(RuntimeTerm::Bool(true)),
            Box::new(RuntimeTerm::Pair(
                Box::new(RuntimeTerm::Nat(3)),
                Box::new(RuntimeTerm::Nat(7)),
            )),
        ),
        RuntimeTerm::Nat(3),
    );
}

#[test]
fn runtime_projection_preserves_unboxed_values() {
    // A Sigma whose other component was erased may contain a scalar or a
    // function directly. Projections must retain this runtime convention.
    for value in [
        RuntimeTerm::Unit,
        RuntimeTerm::Bool(true),
        RuntimeTerm::Nat(3),
        RuntimeTerm::Closure(Box::new(RuntimeTerm::Var(0)), Vec::new()),
    ] {
        for projected in [
            RuntimeTerm::Fst(Box::new(value.clone())),
            RuntimeTerm::Snd(Box::new(value.clone())),
        ] {
            assert_eq!(eval_runtime(&projected, &[]), value);
        }
    }
}

#[test]
fn nested_sigma_projection_preserves_pair_after_zero_quantity_erasure() {
    let pair = "((Z, (S(Z), S(S(Z)))) : sigma :^0 (x : Nat) * (sigma (y : Nat) * Nat))";
    let one = Value::Succ(Box::new(Value::Zero));
    let two = Value::Succ(Box::new(one.clone()));
    assert_closed_erasure(
        &alloc::format!("{pair}.2"),
        Value::Pair(Box::new(one.clone()), Box::new(two)),
        RuntimeTerm::Pair(Box::new(RuntimeTerm::Nat(1)), Box::new(RuntimeTerm::Nat(2))),
    );
    assert_closed_erasure(&alloc::format!("{pair}.2.1"), one, RuntimeTerm::Nat(1));
}

#[test]
fn nested_sigma_projection_preserves_pair_after_proof_erasure() {
    let pair = "(((S(Z), S(S(Z))), refl(Z)) : sigma (x : sigma (y : Nat) * Nat) * Id(Nat, Z, Z))";
    let one = Value::Succ(Box::new(Value::Zero));
    let two = Value::Succ(Box::new(one.clone()));
    assert_closed_erasure(
        &alloc::format!("{pair}.1"),
        Value::Pair(Box::new(one), Box::new(two.clone())),
        RuntimeTerm::Pair(Box::new(RuntimeTerm::Nat(1)), Box::new(RuntimeTerm::Nat(2))),
    );
    assert_closed_erasure(&alloc::format!("{pair}.1.2"), two, RuntimeTerm::Nat(2));
}

#[test]
fn nested_sigma_projection_retains_both_computational_components() {
    let first = "(((S(Z), S(S(Z))), Z) : sigma (x : sigma (y : Nat) * Nat) * Nat)";
    let second = "((Z, (S(Z), S(S(Z)))) : sigma (x : Nat) * (sigma (y : Nat) * Nat))";
    for source in [alloc::format!("{first}.1"), alloc::format!("{second}.2")] {
        let one = Value::Succ(Box::new(Value::Zero));
        let two = Value::Succ(Box::new(one.clone()));
        assert_closed_erasure(
            &source,
            Value::Pair(Box::new(one), Box::new(two)),
            RuntimeTerm::Pair(Box::new(RuntimeTerm::Nat(1)), Box::new(RuntimeTerm::Nat(2))),
        );
    }
    for source in [alloc::format!("{first}.2"), alloc::format!("{second}.1")] {
        assert_closed_erasure(&source, Value::Zero, RuntimeTerm::Nat(0));
    }
}

#[test]
#[cfg(feature = "std")]
fn reg_p1_1_unifier_rejects_cyclic_occurs_check() {
    let ast = Ast::new();
    let turbine = TurbineEngine::new(4);
    let m = turbine.new_meta();
    let meta_val = Value::Meta(m, Vec::new());
    let cyclic_val = Value::Succ(Box::new(meta_val.clone()));

    assert!(
        !Checker::unify(&ast, &meta_val, &cyclic_val, 0, &turbine),
        "Cyclic unification ?m = Succ(?m) must be rejected by occurs check"
    );
    // Subsequent comparison of ?m with itself must succeed without stack overflow.
    assert!(Checker::unify(&ast, &meta_val, &meta_val, 0, &turbine));
}

#[test]
#[cfg(feature = "std")]
fn reg_p1_2_concurrent_meta_unification_rejects_incompatible_solutions() {
    let ast = Ast::new();
    let mut saw_double_accept = false;
    for _ in 0..4096 {
        let turbine = TurbineEngine::new(4);
        let m = turbine.new_meta();
        let meta_val = Value::Meta(m, Vec::new());
        let barrier = std::sync::Barrier::new(2);

        let (r1, r2) = std::thread::scope(|s| {
            let h1 = s.spawn(|| {
                barrier.wait();
                Checker::unify(&ast, &meta_val, &Value::Bool, 0, &turbine)
            });
            let h2 = s.spawn(|| {
                barrier.wait();
                Checker::unify(&ast, &meta_val, &Value::NatType, 0, &turbine)
            });
            (h1.join().unwrap(), h2.join().unwrap())
        });

        if r1 && r2 {
            saw_double_accept = true;
            break;
        }
        assert!(
            r1 || r2,
            "At least one thread must succeed solving the fresh metavariable"
        );
    }
    assert!(
        !saw_double_accept,
        "Two threads must never both succeed unifying the same metavariable with Bool and NatType"
    );
}

#[test]
fn reg_p1_3_induction_rejects_duplicating_linear_base_via_step() {
    // fn 1 (x : Nat) -> Ind(fn _ -> Nat, x, fn _ -> fn w ih -> Ind(fn _ -> Nat, ih, fn _ -> fn 1 acc -> Succ(acc), ih), Succ(Z))
    // Here `x` is declared linear (Q=1) and passed as base case `z = x`, while the step duplicates `ih` (observed Omega).
    let mut ast = Ast::new();
    let nat_ty = ast.push(Expr::NatType).unwrap();
    let mot_body = ast.push(Expr::NatType).unwrap();
    let mot = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::Omega,
            body: mot_body,
        })
        .unwrap();

    // Outer linear parameter `x` is at De Bruijn level 0.
    let var_x = ast.push(Expr::Var(Level(0))).unwrap();

    // Inside `s`: level 1 is `n`, level 2 is `ih`.
    // Duplicate `ih` by using it both as base and target of an inner `Ind` (or any expression using level 2 twice).
    let inner_mot_body = ast.push(Expr::NatType).unwrap();
    let inner_mot = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::Omega,
            body: inner_mot_body,
        })
        .unwrap();
    let ih_use1 = ast.push(Expr::Var(Level(2))).unwrap();
    let ih_use2 = ast.push(Expr::Var(Level(2))).unwrap();
    let inner_acc = ast.push(Expr::Var(Level(4))).unwrap();
    let inner_succ_acc = ast.push(Expr::Succ(inner_acc)).unwrap();
    let inner_s2 = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::One,
            body: inner_succ_acc,
        })
        .unwrap();
    let inner_s1 = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::Zero,
            body: inner_s2,
        })
        .unwrap();
    let dup_ih = ast
        .push(Expr::Ind {
            mot: inner_mot,
            z: ih_use1,
            s: inner_s1,
            target: ih_use2,
        })
        .unwrap();

    let s_inner = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::Omega,
            body: dup_ih,
        })
        .unwrap();
    let s = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::Zero,
            body: s_inner,
        })
        .unwrap();

    let z_lit = ast.push(Expr::Zero).unwrap();
    let one_lit = ast.push(Expr::Succ(z_lit)).unwrap();
    let ind = ast
        .push(Expr::Ind {
            mot,
            z: var_x,
            s,
            target: one_lit,
        })
        .unwrap();

    let fn_term = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::One,
            body: ind,
        })
        .unwrap();
    let pi_cod = ast.push(Expr::NatType).unwrap();
    let pi_ty = ast
        .push(Expr::Pi {
            plicity: Plicity::Explicit,
            quantity: Quantity::One,
            domain: nat_ty,
            codomain: pi_cod,
        })
        .unwrap();
    let ann = ast
        .push(Expr::Ann {
            term: fn_term,
            ty: pi_ty,
        })
        .unwrap();

    let res = synthesize(&ast, ann, &[]);
    assert!(
        res.is_err(),
        "Induction duplicating linear base resource `x` via `ih` must be rejected, got: {:?}",
        res
    );
}

#[test]
fn reg_p1_4_erasure_drops_zero_quantity_computational_arguments() {
    // ((fn 0 x -> True) : fn 0 (x : Nat) -> Bool) Z
    let mut ast = Ast::new();
    let nat_ty = ast.push(Expr::NatType).unwrap();
    let bool_ty = ast.push(Expr::Bool).unwrap();
    let pi_ty = ast
        .push(Expr::Pi {
            plicity: Plicity::Explicit,
            quantity: Quantity::Zero,
            domain: nat_ty,
            codomain: bool_ty,
        })
        .unwrap();
    let t_val = ast.push(Expr::True).unwrap();
    let lam = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::Zero,
            body: t_val,
        })
        .unwrap();
    let ann_fn = ast
        .push(Expr::Ann {
            term: lam,
            ty: pi_ty,
        })
        .unwrap();
    let z_arg = ast.push(Expr::Zero).unwrap();
    let app = ast
        .push(Expr::App {
            plicity: Plicity::Explicit,
            function: ann_fn,
            argument: z_arg,
        })
        .unwrap();

    assert!(synthesize(&ast, app, &[]).is_ok());
    assert_eq!(eval(&ast, app, &[], None), Value::True);

    let erased = erase_expression(&ast, app).unwrap();
    let evaluated = eval_runtime(&erased, &[]);
    assert_eq!(
        evaluated,
        RuntimeTerm::Bool(true),
        "Erased application of Q=0 parameter to Z must evaluate to Bool(true), not get stuck as {:?}",
        evaluated
    );
}

#[test]
fn reg_p1_5_erasure_preserves_projections_on_variables() {
    // ((fn p -> p.2) : (Sigma (x : Nat) * Bool) -> Bool) (Z, True)
    let mut ast = Ast::new();
    let nat_ty = ast.push(Expr::NatType).unwrap();
    let bool_ty1 = ast.push(Expr::Bool).unwrap();
    let sigma_ty = ast
        .push(Expr::Sigma {
            quantity: Quantity::Omega,
            domain: nat_ty,
            codomain: bool_ty1,
        })
        .unwrap();
    let bool_ty2 = ast.push(Expr::Bool).unwrap();
    let pi_ty = ast
        .push(Expr::Pi {
            plicity: Plicity::Explicit,
            quantity: Quantity::Omega,
            domain: sigma_ty,
            codomain: bool_ty2,
        })
        .unwrap();

    let var_p = ast.push(Expr::Var(Level(0))).unwrap();
    let proj_snd = ast.push(Expr::Snd(var_p)).unwrap();
    let lam = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::Omega,
            body: proj_snd,
        })
        .unwrap();
    let ann_fn = ast
        .push(Expr::Ann {
            term: lam,
            ty: pi_ty,
        })
        .unwrap();

    let z_val = ast.push(Expr::Zero).unwrap();
    let t_val = ast.push(Expr::True).unwrap();
    let pair_arg = ast
        .push(Expr::Pair {
            first: z_val,
            second: t_val,
        })
        .unwrap();
    let pair_sigma_nat = ast.push(Expr::NatType).unwrap();
    let pair_sigma_bool = ast.push(Expr::Bool).unwrap();
    let pair_sigma = ast
        .push(Expr::Sigma {
            quantity: Quantity::Omega,
            domain: pair_sigma_nat,
            codomain: pair_sigma_bool,
        })
        .unwrap();
    let ann_pair = ast
        .push(Expr::Ann {
            term: pair_arg,
            ty: pair_sigma,
        })
        .unwrap();

    let app = ast
        .push(Expr::App {
            plicity: Plicity::Explicit,
            function: ann_fn,
            argument: ann_pair,
        })
        .unwrap();

    assert!(synthesize(&ast, app, &[]).is_ok());
    assert_eq!(eval(&ast, app, &[], None), Value::True);

    let erased = erase_expression(&ast, app).unwrap();
    let evaluated = eval_runtime(&erased, &[]);
    assert_eq!(
        evaluated,
        RuntimeTerm::Bool(true),
        "Projection p.2 on runtime variable must evaluate to Bool(true), got {:?}",
        evaluated
    );
}

#[test]
fn reg_p1_6_c_codegen_preserves_nat_rec_semantics() {
    // Ind(fn _ -> Nat, Z, fn _ -> fn acc -> Succ(acc), Succ(Z)) => evaluates to 1
    let mut ast = Ast::new();
    let mot_body = ast.push(Expr::NatType).unwrap();
    let mot = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::Omega,
            body: mot_body,
        })
        .unwrap();
    let z_base = ast.push(Expr::Zero).unwrap();
    let var_acc = ast.push(Expr::Var(Level(1))).unwrap();
    let succ_acc = ast.push(Expr::Succ(var_acc)).unwrap();
    let s2 = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::One,
            body: succ_acc,
        })
        .unwrap();
    let s1 = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::Omega,
            body: s2,
        })
        .unwrap();
    let z_arg = ast.push(Expr::Zero).unwrap();
    let target_one = ast.push(Expr::Succ(z_arg)).unwrap();
    let ind = ast
        .push(Expr::Ind {
            mot,
            z: z_base,
            s: s1,
            target: target_one,
        })
        .unwrap();

    assert!(synthesize(&ast, ind, &[]).is_ok());
    assert_eq!(
        eval(&ast, ind, &[], None),
        Value::Succ(Box::new(Value::Zero))
    );

    let erased = erase_expression(&ast, ind).unwrap();
    assert_eq!(eval_runtime(&erased, &[]), RuntimeTerm::Nat(1));

    let c_code = emit_c_code(&erased, "compute_one");
    assert!(
        !c_code.contains("return 0ULL;"),
        "Generated C99 code for NatRec returning 1 must not silently emit `return 0ULL;`: {}",
        c_code
    );
    assert!(
        c_code.contains("__axiom0_natrec_0(0ULL, 1ULL)"),
        "Generated C99 code must invoke the synthesized NatRec loop helper: {}",
        c_code
    );
}

#[test]
fn reg_p1_5_erasure_unboxes_variable_projection_with_erased_component() {
    // ((fn p -> p.1) : (Sigma (x : Nat) * Id(Nat, x, x)) -> Nat) (Succ(Z), refl(Succ(Z)))
    let mut ast = Ast::new();
    let nat_ty1 = ast.push(Expr::NatType).unwrap();
    let nat_ty2 = ast.push(Expr::NatType).unwrap();
    let var_x1 = ast.push(Expr::Var(Level(0))).unwrap();
    let var_x2 = ast.push(Expr::Var(Level(0))).unwrap();
    let id_ty = ast
        .push(Expr::IdType {
            ty: nat_ty2,
            lhs: var_x1,
            rhs: var_x2,
        })
        .unwrap();
    let sigma_ty = ast
        .push(Expr::Sigma {
            quantity: Quantity::Omega,
            domain: nat_ty1,
            codomain: id_ty,
        })
        .unwrap();
    let nat_ret = ast.push(Expr::NatType).unwrap();
    let pi_ty = ast
        .push(Expr::Pi {
            plicity: Plicity::Explicit,
            quantity: Quantity::Omega,
            domain: sigma_ty,
            codomain: nat_ret,
        })
        .unwrap();

    let var_p = ast.push(Expr::Var(Level(0))).unwrap();
    let proj_fst = ast.push(Expr::Fst(var_p)).unwrap();
    let lam = ast
        .push(Expr::Lambda {
            plicity: Plicity::Explicit,
            quantity: Quantity::Omega,
            body: proj_fst,
        })
        .unwrap();
    let ann_fn = ast
        .push(Expr::Ann {
            term: lam,
            ty: pi_ty,
        })
        .unwrap();

    let z1 = ast.push(Expr::Zero).unwrap();
    let s_z1 = ast.push(Expr::Succ(z1)).unwrap();
    let z2 = ast.push(Expr::Zero).unwrap();
    let s_z2 = ast.push(Expr::Succ(z2)).unwrap();
    let refl_sz = ast.push(Expr::Refl(s_z2)).unwrap();
    let pair_arg = ast
        .push(Expr::Pair {
            first: s_z1,
            second: refl_sz,
        })
        .unwrap();
    let nat_ty3 = ast.push(Expr::NatType).unwrap();
    let nat_ty4 = ast.push(Expr::NatType).unwrap();
    let var_x3 = ast.push(Expr::Var(Level(0))).unwrap();
    let var_x4 = ast.push(Expr::Var(Level(0))).unwrap();
    let id_ty2 = ast
        .push(Expr::IdType {
            ty: nat_ty4,
            lhs: var_x3,
            rhs: var_x4,
        })
        .unwrap();
    let sigma_ty2 = ast
        .push(Expr::Sigma {
            quantity: Quantity::Omega,
            domain: nat_ty3,
            codomain: id_ty2,
        })
        .unwrap();
    let ann_pair = ast
        .push(Expr::Ann {
            term: pair_arg,
            ty: sigma_ty2,
        })
        .unwrap();

    let app = ast
        .push(Expr::App {
            plicity: Plicity::Explicit,
            function: ann_fn,
            argument: ann_pair,
        })
        .unwrap();

    assert!(synthesize(&ast, app, &[]).is_ok());
    let erased = erase_expression(&ast, app).unwrap();
    assert_eq!(eval_runtime(&erased, &[]), RuntimeTerm::Nat(1));
}

// Compile all the scalar selections in a single translation unit.
fn assert_selection_codegen(cases: &[(RuntimeTerm, u64)]) {
    let mut code = alloc::string::String::new();
    let mut checks = alloc::string::String::new();
    for (i, (term, expected)) in cases.iter().enumerate() {
        assert_eq!(eval_runtime(term, &[]), RuntimeTerm::Nat(*expected));
        let name = alloc::format!("select_field_{i}");
        code.push_str(&try_emit_c_code(term, &name).unwrap());
        checks.push_str(&alloc::format!(
            "if ({name}() != {expected}ULL) return {};\n",
            i + 1
        ));
    }
    code.push_str(&alloc::format!(
        "int main(void) {{\n{checks}return 0;\n}}\n"
    ));
    run_c(&code);
}

fn run_c(code: &str) {
    use std::{fs, process::Command};

    let dir = std::env::temp_dir().join(alloc::format!(
        "axiom-codegen-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir(&dir).unwrap();
    let src = dir.join("test.c");
    let bin = dir.join("test");
    fs::write(&src, code).unwrap();
    let status = Command::new(std::env::var_os("CC").unwrap_or_else(|| "cc".into()))
        .arg("-std=c99")
        .args(["-Wall", "-Wextra", "-Werror"])
        .arg(&src)
        .arg("-o")
        .arg(&bin)
        .status()
        .unwrap();
    let result = status.success().then(|| Command::new(&bin).status());
    fs::remove_dir_all(dir).unwrap();
    assert!(
        matches!(result, Some(Ok(s)) if s.success()),
        "{result:?}\n{code}"
    );
}

#[test]
fn conditional_pair_codegen() {
    use RuntimeTerm::*;
    let mut cases = Vec::new();
    for (flag, first, second) in [(true, 3, 7), (false, 11, 13)] {
        let pair = If {
            cond: Box::new(Bool(flag)),
            conseq: Box::new(Pair(Box::new(Nat(3)), Box::new(Nat(7)))),
            alt: Box::new(Pair(Box::new(Nat(11)), Box::new(Nat(13)))),
        };
        cases.push((Fst(Box::new(pair.clone())), first));
        cases.push((Snd(Box::new(pair)), second));
    }
    assert_selection_codegen(&cases);
}

#[test]
fn nested_conditional_pair_codegen() {
    let ty = "sigma (p : sigma (a : Nat) * Nat) * (sigma (b : Nat) * Nat)";
    let left = "((Z, S(Z)), (S(S(Z)), S(S(S(Z)))))";
    let right = "((S(S(S(Z))), S(S(Z))), (S(Z), Z))";
    let mut cases = Vec::new();
    for (flag, expected) in [("True", [0, 1, 2, 3]), ("False", [3, 2, 1, 0])] {
        for (path, n) in [".1.1", ".1.2", ".2.1", ".2.2"].into_iter().zip(expected) {
            let source =
                alloc::format!("(if {flag} then ({left} : {ty}) else ({right} : {ty})){path}");
            let tokens = crate::lexer::Lexer::new(&source).tokenize_all().unwrap();
            let mut ast = Ast::new();
            let root = crate::parser::Parser::new(&tokens, &mut ast, &[])
                .parse_expression()
                .unwrap();
            assert_eq!(synthesize(&ast, root, &[]).unwrap().ty, Value::NatType);
            let value = (0..n).fold(Value::Zero, |v, _| Value::Succ(Box::new(v)));
            assert_eq!(eval(&ast, root, &[], None), value, "{source}");
            cases.push((erase_expression(&ast, root).unwrap(), n));
        }
    }
    assert_selection_codegen(&cases);
}

#[test]
fn nested_selection_requires_a_scalar_in_both_branches() {
    use RuntimeTerm::*;
    let pair = || Pair(Box::new(Nat(3)), Box::new(Nat(7)));
    let wrap = |field| Pair(Box::new(Nat(0)), Box::new(field));
    for (field, error) in [
        (Nat(1), "dynamic pair projection"),
        (
            Pair(Box::new(pair()), Box::new(Nat(1))),
            "pair-valued result",
        ),
    ] {
        // Even a statically untaken branch must support the complete path.
        let term = Fst(Box::new(Snd(Box::new(If {
            cond: Box::new(Bool(true)),
            conseq: Box::new(wrap(pair())),
            alt: Box::new(wrap(field)),
        }))));
        assert_eq!(eval_runtime(&term, &[]), Nat(3));
        assert_eq!(
            try_emit_c_code(&term, "select_field"),
            Err(CodegenError::UnsupportedTerm(error))
        );
    }
}

#[test]
fn direct_scalar_applications_match_both_evaluators() {
    for (source, expected) in [
        ("((fn :^1 x -> S(x)) : fn :^1 (x : Nat) -> Nat) S(Z)", 2),
        (
            "((fn x -> fn y -> x) : fn (x : Nat) -> fn (y : Nat) -> Nat) S(Z) Z",
            1,
        ),
        (
            "((fn x -> fn y -> y) : fn (x : Nat) -> fn (y : Nat) -> Nat) S(Z) Z",
            0,
        ),
        (
            "((fn x -> ((fn y -> if y then S(x) else x) : fn (y : Bool) -> Nat) True) : fn (x : Nat) -> Nat) S(Z)",
            2,
        ),
        (
            "(((fn x -> (x, S(x))) : fn (x : Nat) -> (sigma (y : Nat) * Nat)) S(Z)).2",
            2,
        ),
    ] {
        let value = (0..expected).fold(Value::Zero, |v, _| Value::Succ(Box::new(v)));
        let term = assert_closed_erasure(source, value, RuntimeTerm::Nat(expected));
        let code = try_emit_c_code(&term, "answer").unwrap();
        run_c(&alloc::format!(
            "{code}\nint main(void) {{ return answer() != {expected}ULL; }}"
        ));
    }
}

#[test]
fn direct_call_arguments_cannot_capture_prior_parameters() {
    use RuntimeTerm::*;
    let f = Lam(Box::new(Lam(Box::new(Var(1)))));
    let partial = App(Box::new(f), Box::new(Nat(4)));
    assert!(matches!(
        try_emit_c_code(&partial, "partial"),
        Err(CodegenError::UnsupportedTerm(_))
    ));
    let bad = App(Box::new(partial), Box::new(Var(0)));
    assert_eq!(
        try_emit_c_code(&bad, "bad"),
        Err(CodegenError::UnboundVariable(0))
    );
}

#[test]
fn issuer_derives_contract_from_retained_arguments() {
    let src = "let step : fn :^0 (ignored : Nat) -> fn :^1 (n : Nat) -> fn (b : Bool) -> Nat =
        fn :^0 ignored -> fn :^1 n -> fn b -> if b then S(n) else n;";
    let prepared = prepare_certificate(src, "move_cursor").unwrap();
    assert_eq!(prepared.signature, "move_cursor 1Nat Bool -> Nat");
    assert_eq!(
        prepared.c99,
        compile_c99_with_witness(src, "move_cursor").unwrap()
    );
    let toggle = "let same : fn :^1 (b : Bool) -> Bool = fn :^1 b -> b;";
    assert_eq!(
        prepare_certificate(toggle, "flag").unwrap().signature,
        "flag 1Bool -> Bool"
    );
    assert!(matches!(
        prepare_certificate("Z", "constant"),
        Err(CompileError::NoLinearInput)
    ));
}

#[test]
fn usage_witness_describes_only_retained_levels_and_preserves_c_bytes() {
    let src = "let step : fn :^0 (p : Id(Nat, Z, Z)) -> fn :^1 (n : Nat) -> fn (b : Bool) -> Nat =
        fn :^0 p -> fn :^1 n -> fn b -> if b then S(n) else n;";
    let normal = compile_c99(src, "step").unwrap();
    let witnessed = compile_c99_with_witness(src, "step").unwrap();
    let header = "// AXIOM-0 usage-v1\n//| v1\n//| v0\n//| S\n//| v0\n//| I\n";
    assert_eq!(witnessed.strip_prefix(header), Some(normal.as_str()));
    run_c(&alloc::format!(
        "{witnessed}\nint main(void) {{ return step(2, false) != 2 || step(2, true) != 3; }}"
    ));
}

#[test]
fn usage_witness_rejects_projection_loss_and_invalid_exports() {
    let src = "let step : fn :^1 (n : Nat) -> Nat =
        fn :^1 n -> ((n, Z) : sigma :^1 (i : Nat) * Nat).2;";
    assert!(matches!(
        compile_c99_with_witness(src, "step"),
        Err(CompileError::RuntimeUsage { parameter: 0, .. })
    ));
    assert!(matches!(
        compile_c99_with_witness("Z", "uint64_t"),
        Err(CompileError::Backend(CodegenError::InvalidFunctionName))
    ));
    assert!(matches!(
        compile_c99_with_witness("Z; True", "extra"),
        Err(CompileError::Parse(_))
    ));
}

#[test]
fn checked_export_accepts_dynamic_audio_block_inputs() {
    let source = "let advance : fn :^1 (cursor : Nat) -> fn (gap : Bool) -> Nat =
        fn :^1 cursor -> fn gap -> if gap then S(S(cursor)) else S(cursor);";
    let code = compile_c99(source, "advance_block").unwrap();
    run_c(&alloc::format!(
        "{code}
        int main(void) {{
            uint64_t (*step)(uint64_t, bool) = advance_block;
            for (uint64_t n = 0; n < 4096; ++n) {{
                if (step(n, false) != n + 1 || step(n, true) != n + 2) return 1;
            }}
            return step(UINT64_MAX - 1, true) != UINT64_MAX ||
                   step(UINT64_MAX, false) != UINT64_MAX;
        }}"
    ));
}

#[test]
fn checked_export_rejects_lost_or_duplicated_state() {
    for body in [
        "Z",
        "if gap then Z else S(cursor)",
        "ind(fn n -> Nat, cursor, fn :^0 n -> fn :^1 acc -> S(acc), cursor)",
    ] {
        let source = alloc::format!(
            "let step : fn :^1 (cursor : Nat) -> fn (gap : Bool) -> Nat =\n  fn :^1 cursor -> fn gap -> {body};"
        );
        assert!(
            matches!(
                compile_c99(&source, "advance_block"),
                Err(CompileError::Check {
                    error: crate::elaborator::Error::UsageMismatch {
                        declared: Quantity::One,
                        ..
                    },
                    location: Some((2, 3)),
                })
            ),
            "{source}"
        );
    }
}

#[test]
fn checked_export_reindexes_after_erased_parameters() {
    let source =
        "let choose : fn (a : Bool) -> fn :^0 (p : Id(Nat, Z, Z)) -> fn (b : Bool) -> Bool =
        fn a -> fn :^0 p -> fn b -> if a then b else True;";
    let code = compile_c99(source, "choose").unwrap();
    run_c(&alloc::format!(
        "{code}
        int main(void) {{
            bool (*f)(bool, bool) = choose;
            return !f(false, false) || !f(false, true) || f(true, false) || !f(true, true);
        }}"
    ));
}

#[test]
fn checked_export_preserves_levels_inside_recursion_and_calls() {
    let source = "let add : fn (start : Nat) -> fn (count : Nat) -> Nat =
        fn start -> fn count ->
            ind(fn n -> Nat, start, fn :^0 i -> fn :^1 acc ->
                ((fn :^1 x -> S(x)) : fn :^1 (x : Nat) -> Nat) acc, count);";
    let code = compile_c99(source, "add_steps").unwrap();
    run_c(&alloc::format!(
        "{code}
        int main(void) {{
            return add_steps(9, 0) != 9 || add_steps(10, 4) != 14 ||
                   add_steps(UINT64_MAX - 1, 3) != UINT64_MAX;
        }}"
    ));
}

#[test]
fn checked_export_consumes_the_entire_source_and_requires_a_scalar_abi() {
    assert!(matches!(
        compile_c99("Z; True", "extra"),
        Err(CompileError::Parse(_))
    ));
    assert!(matches!(
        compile_c99("let bad : Nat = True;", "bad"),
        Err(CompileError::Check { .. })
    ));
    for source in [
        "((Z, Z) : sigma (n : Nat) * Nat)",
        "(fn f -> f Z) : fn (f : fn (n : Nat) -> Nat) -> Nat",
    ] {
        assert!(matches!(
            compile_c99(source, "bad"),
            Err(CompileError::Backend(CodegenError::UnsupportedTerm(_)))
        ));
    }
}

#[test]
fn checked_export_rejects_reserved_c_names() {
    for name in [
        "",
        "3rd",
        "a-b",
        "while",
        "bool",
        "uint64_t",
        "UINT64_MAX",
        "__axiom0_succ",
        "main",
    ] {
        assert!(
            matches!(
                compile_c99("Z", name),
                Err(CompileError::Backend(CodegenError::InvalidFunctionName))
            ),
            "{name}"
        );
    }
    assert!(compile_c99("Z", "interval_t").is_ok());
}

#[test]
fn checked_exports_can_share_a_translation_unit() {
    let increment = "((fn x -> S(x)) : fn (x : Nat) -> Nat) Z";
    let one = compile_c99(increment, "one").unwrap();
    let two = compile_c99(&alloc::format!("S({increment})"), "two").unwrap();
    run_c(&alloc::format!(
        "{one}\n{two}\nint main(void) {{ return one() != 1 || two() != 2; }}"
    ));
}

#[test]
fn export_checks_linear_use_after_projection_and_specialization() {
    let discard = "((cursor, Z) : sigma :^1 (n : Nat) * Nat).2";
    for body in [
        discard,
        "((Z, cursor) : sigma (n : Nat) * Nat).1",
        "if gap then ((cursor, Z) : sigma :^1 (n : Nat) * Nat).2 else cursor",
        "((fn :^1 n -> ((n, Z) : sigma :^1 (i : Nat) * Nat).2) : fn :^1 (n : Nat) -> Nat) cursor",
        "ind(fn n -> Nat, cursor, fn :^0 i -> fn :^1 acc -> ((Z, acc) : sigma (x : Nat) * Nat).1, S(Z))",
    ] {
        let src = alloc::format!(
            "let step : fn :^1 (cursor : Nat) -> fn (gap : Bool) -> Nat =
            fn :^1 cursor -> fn gap -> {body};"
        );
        assert!(
            matches!(
                compile_c99(&src, "advance_block"),
                Err(CompileError::RuntimeUsage { parameter: 0, .. })
            ),
            "{body}"
        );
    }
    let good = "let step : fn :^1 (cursor : Nat) -> Nat =
        fn :^1 cursor -> ((S(cursor), Z) : sigma :^1 (n : Nat) * Nat).1;";
    let code = compile_c99(good, "advance_block").unwrap();
    run_c(&alloc::format!(
        "{code}\nint main(void) {{ return advance_block(99) != 100; }}"
    ));
}

#[test]
fn export_specializes_higher_order_calls_and_partial_applications() {
    let twice = "let step : fn :^1 (cursor : Nat) -> Nat = fn :^1 cursor ->
        ((fn f -> fn :^1 x -> f (f x)) : fn (f : fn :^1 (a : Nat) -> Nat) -> fn :^1 (x : Nat) -> Nat)
        ((fn :^1 n -> S(n)) : fn :^1 (n : Nat) -> Nat) cursor;";
    let capture = "let add_flag : fn (flag : Bool) -> fn :^1 (x : Nat) -> Nat =
        fn flag -> fn :^1 x ->
            ((fn f -> fn :^1 y -> f y) : fn (f : fn :^1 (n : Nat) -> Nat) -> fn :^1 (y : Nat) -> Nat)
            (fn :^1 z -> if flag then S(z) else z) x;";
    let partial =
        "((fn x -> fn y -> if y then S(x) else x) : fn (x : Nat) -> fn (y : Bool) -> Nat) S(Z)";
    let code = compile_c99(twice, "twice").unwrap()
        + &compile_c99(capture, "add_flag").unwrap()
        + &compile_c99(partial, "partial").unwrap();
    run_c(&alloc::format!("{code}
        int main(void) {{
            for (uint64_t n = 0; n < 128; ++n) {{
                if (twice(n) != n+2 || add_flag(true, n) != n+1 || add_flag(false, n) != n) return 1;
            }}
            return partial(true) != 2 || partial(false) != 1 || twice(UINT64_MAX) != UINT64_MAX;
        }}"));
}

#[test]
fn differential_specialization_under_branches_recursion_and_captures() {
    // Each program runs before erasure, after erasure, and as compiled C.
    // The independent arithmetic oracle fixes the expected value at every input.
    use alloc::{format, string::String};
    let mut code = String::new();
    let mut main = String::from("int main(void) {\n");
    type Case = (&'static str, fn(u64, u64) -> u64);
    let advance: fn(u64, u64) -> u64 = |n, bit| n + 2 * bit;
    let programs: [Case; 5] = [
        (
            "((fn f -> f (f n)) : fn (f : fn (x : Nat) -> Nat) -> Nat)
            (fn x -> if flag then S(x) else x)",
            advance,
        ),
        (
            "((fn f -> f n) : fn (f : fn (x : Nat) -> Nat) -> Nat)
            (if flag then ((fn x -> S(S(x))) : fn (x : Nat) -> Nat) else (fn x -> x))",
            advance,
        ),
        (
            "((fn p -> if flag then p.2 else p.1) : fn (p : sigma (a : Nat) * Nat) -> Nat)
            (n, S(S(n)))",
            advance,
        ),
        (
            "((fn f -> ind(fn i -> Nat, Z, fn i -> fn acc -> f acc, n))
            : fn (f : fn (x : Nat) -> Nat) -> Nat) (fn x -> if flag then S(S(x)) else S(x))",
            |n, bit| n * (1 + bit),
        ),
        (
            "((fn f -> fn n -> f n) : fn (f : fn (x : Nat) -> Nat) -> fn (y : Nat) -> Nat)
            (fn x -> if flag then S(n) else x) Z",
            |n, bit| (n + 1) * bit,
        ),
    ];
    for (i, (body, rule)) in programs.iter().enumerate() {
        let source =
            format!("((fn n -> fn flag -> {body}) : fn (n : Nat) -> fn (flag : Bool) -> Nat)");
        let name = format!("case_{i}");
        code.push_str(&compile_c99(&source, &name).unwrap());
        for n in 0..8 {
            let nat = (0..n).fold(String::from("Z"), |v, _| format!("S({v})"));
            for flag in [false, true] {
                let expected = rule(n, u64::from(flag));
                let input = format!("{source} {nat} {}", if flag { "True" } else { "False" });
                let value = (0..expected).fold(Value::Zero, |v, _| Value::Succ(Box::new(v)));
                assert_closed_erasure(&input, value, RuntimeTerm::Nat(expected));
                main.push_str(&format!(
                    "if ({name}({n}, {flag}) != {expected}) return {};\n",
                    i + 1
                ));
            }
        }
    }
    run_c(&(code + &main + "return 0; }"));
}

#[test]
fn erasure_collapses_large_naturals_before_runtime() {
    let mut ast = Ast::new();
    let mut root = ast.push(Expr::Zero).unwrap();
    for _ in 0..50_000 {
        root = ast.push(Expr::Succ(root)).unwrap();
    }
    assert_eq!(synthesize(&ast, root, &[]).unwrap().ty, Value::NatType);
    assert_eq!(
        erase_expression(&ast, root).unwrap(),
        RuntimeTerm::Nat(50_000)
    );
}

#[test]
fn erasure_bounds_open_runs_and_unchecked_trees() {
    let mut ast = Ast::new();
    let mut open = ast.push(Expr::Var(Level(0))).unwrap();
    let mut nested = ast.push(Expr::Zero).unwrap();
    for _ in 1..crate::ast::MAX_TERM_DEPTH {
        open = ast.push(Expr::Succ(open)).unwrap();
        nested = ast.push(Expr::Fst(nested)).unwrap();
    }
    assert!(erase_expression(&ast, open).is_ok());
    let open = ast.push(Expr::Succ(open)).unwrap();
    let nested = ast.push(Expr::Fst(nested)).unwrap();
    for root in [open, nested] {
        assert_eq!(
            erase_expression(&ast, root),
            Err(AstError::ErasureDepthExceeded {
                root,
                limit: crate::ast::MAX_TERM_DEPTH
            })
        );
    }
}

#[test]
fn erasure_handles_nested_conditions_at_the_limit() {
    let mut ast = Ast::new();
    let mut root = ast.push(Expr::True).unwrap();
    for _ in 1..crate::ast::MAX_TERM_DEPTH {
        let cond = ast.push(Expr::True).unwrap();
        let alt = ast.push(Expr::False).unwrap();
        root = ast
            .push(Expr::If {
                cond,
                conseq: root,
                alt,
            })
            .unwrap();
    }
    assert_eq!(synthesize(&ast, root, &[]).unwrap().ty, Value::Bool);
    let term = erase_expression(&ast, root).unwrap();
    assert_eq!(eval_runtime(&term, &[]), RuntimeTerm::Bool(true));
}

#[test]
fn nested_branches_fit_on_a_small_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let n = crate::ast::MAX_TERM_DEPTH - 1;
            let source = alloc::format!(
                "{}True{}",
                "if True then ".repeat(n),
                " else False".repeat(n)
            );
            let term = assert_closed_erasure(&source, Value::True, RuntimeTerm::Bool(true));
            assert_eq!(term.node_count(), 3 * n + 1);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn runtime_successors_use_explicit_frames() {
    let mut term = RuntimeTerm::Nat(7);
    for _ in 0..20000 {
        term = RuntimeTerm::Succ(Box::new(term))
    }
    assert_eq!(term.node_count(), 20001);
    assert_eq!(eval_runtime(&term, &[]), RuntimeTerm::Nat(20007));
    // The test constructs a tree beyond the normal extraction depth limit.
    for mut tree in [term.clone(), term] {
        while let RuntimeTerm::Succ(inner) = tree {
            tree = *inner;
        }
        assert_eq!(tree, RuntimeTerm::Nat(7));
    }
}

#[test]
fn nested_mixed_binders_keep_the_outer_runtime_level() {
    let source = alloc::format!(
        "(fn outer -> {}outer) : fn (outer : Bool) -> {}Bool",
        "fn :^0 x -> fn y -> ".repeat(48),
        "fn :^0 (x : Nat) -> fn (y : Bool) -> ".repeat(48)
    );
    let tokens = crate::lexer::Lexer::new(&source).tokenize_all().unwrap();
    let mut ast = Ast::new();
    let root = crate::parser::Parser::new(&tokens, &mut ast, &[])
        .parse_expression()
        .unwrap();
    synthesize(&ast, root, &[]).unwrap();
    let mut term = erase_expression(&ast, root).unwrap();
    assert_eq!(term.node_count(), 50);
    while let RuntimeTerm::Lam(body) = term {
        term = *body;
    }
    assert_eq!(term, RuntimeTerm::Var(0));
}

#[test]
fn c_emission_accepts_512_levels_and_rejects_513() {
    assert_eq!(codegen::MAX_C_DEPTH, 512);
    let mut term = RuntimeTerm::Nat(0);
    for _ in 1..codegen::MAX_C_DEPTH {
        term = RuntimeTerm::Succ(Box::new(term));
    }
    let code = try_emit_c_code(&term, "count_up").unwrap();
    run_c(&alloc::format!(
        "{code}\nint main(void) {{ return count_up() != 511ULL; }}"
    ));
    let term = RuntimeTerm::Succ(Box::new(term));
    assert_eq!(
        try_emit_c_code(&term, "count_up"),
        Err(CodegenError::UnsupportedTerm("C emission depth exceeded"))
    );
    assert_eq!(
        eval_runtime(&term, &[]),
        RuntimeTerm::Nat(codegen::MAX_C_DEPTH as u64)
    );
}

#[test]
fn deep_c_branches_and_witness_fit_a_small_stack() {
    let code = std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let n = crate::ast::MAX_TERM_DEPTH - 1;
            let src = alloc::format!(
                "{}True{}",
                "if True then ".repeat(n),
                " else False".repeat(n)
            );
            let code = compile_c99_with_witness(&src, "deep").unwrap();
            assert_eq!(code.matches("//| I\n").count(), n);
            let plain = compile_c99(&src, "deep").unwrap();
            assert!(code.ends_with(&plain));
            code
        })
        .unwrap()
        .join()
        .unwrap();
    run_c(&alloc::format!(
        "{code}\nint main(void) {{ return !deep(); }}"
    ));
}

#[test]
fn deep_c_helpers_capture_only_live_levels() {
    let src = alloc::format!(
        "let pick : fn (x : Nat) -> fn (b : Bool) -> Nat = fn x -> fn b -> {}x{};",
        "if b then ".repeat(480),
        " else Z".repeat(480)
    );
    let code = compile_c99(&src, "pick").unwrap();
    assert!(code.contains("_part_"));
    run_c(&alloc::format!(
        "{code}\nint main(void) {{return pick(7,true)!=7 || pick(7,false)!=0;}}"
    ));
}

#[test]
fn static_argument_fallback_discards_partial_branch_results() {
    let src = "((fn f -> f Z) : fn (f : fn (x : Nat) -> Nat) -> Nat) (if True then ((fn x -> S(x)) : fn (x : Nat) -> Nat) else ((fn x -> x) : fn (x : Nat) -> Nat))";
    let code = compile_c99_with_witness(src, "choose").unwrap();
    run_c(&alloc::format!(
        "{code}\nint main(void) {{return choose()!=1;}}"
    ));
}

#[test]
fn projection_paths_cross_word_boundaries_and_survive_branches() {
    use RuntimeTerm::*;
    let wrap = |mut term| {
        for i in 0..130 {
            let other = Box::new(Nat(99));
            term = if i % 2 == 0 {
                Pair(Box::new(term), other)
            } else {
                Pair(other, Box::new(term))
            };
        }
        term
    };
    let mut tree = If {
        cond: Box::new(Bool(false)),
        conseq: Box::new(wrap(Nat(7))),
        alt: Box::new(wrap(Nat(42))),
    };
    // Project the outermost pair first.
    for i in (0..130).rev() {
        tree = if i % 2 == 0 {
            Fst(Box::new(tree))
        } else {
            Snd(Box::new(tree))
        };
    }
    assert_selection_codegen(&[(tree, 42)]);
}
