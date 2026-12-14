//! Optional Cargo workspace wrapper for the pinned rustc-dev toolchain.
#![feature(rustc_private)]
extern crate rustc_driver;
extern crate rustc_hir as hir;
extern crate rustc_interface;
extern crate rustc_middle;
extern crate rustc_span;
use hir::{
    ExprKind,
    intravisit::{self, Visitor},
};
use rustc_middle::ty::{self, TyCtxt, TypeckResults};
use rustc_span::{
    Span,
    def_id::{DefId, LOCAL_CRATE},
};
use std::{env, fs, io::Write, process::ExitCode};

struct Calls<'tcx, 'a> {
    tcx: TyCtxt<'tcx>,
    types: &'tcx TypeckResults<'tcx>,
    package: &'a str,
    out: &'a mut std::io::BufWriter<fs::File>,
}

impl Calls<'_, '_> {
    fn record(&mut self, id: DefId, span: Span, kind: &str) {
        if self.tcx.crate_name(id.krate).as_str() != "metal" {
            return;
        }
        // limen-server also builds a test crate named metal. Its own
        // helpers must not become evidence about the common library.
        if id.is_local() && self.package != "metal" {
            return;
        }
        let map = self.tcx.sess.source_map();
        let at = |span| map.span_to_diagnostic_string(span);
        writeln!(
            self.out,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}",
            self.package,
            self.tcx.crate_name(LOCAL_CRATE),
            kind,
            self.tcx.def_path_str(id),
            at(self.tcx.def_span(id)),
            at(span),
            at(span.source_callsite())
        )
        .unwrap();
    }
}

impl<'tcx> Visitor<'tcx> for Calls<'tcx, '_> {
    fn visit_expr(&mut self, e: &'tcx hir::Expr<'tcx>) {
        match e.kind {
            ExprKind::MethodCall(segment, ..) => {
                if let Some(id) = self.types.type_dependent_def_id(e.hir_id) {
                    self.record(id, segment.ident.span, "method");
                }
            }
            ExprKind::Path(ref path) => {
                if let Some(id) = self.types.qpath_res(path, e.hir_id).opt_def_id() {
                    self.record(id, e.span, "path");
                }
            }
            ExprKind::Field(base, ident) => {
                if let ty::Adt(def, _) = self.types.expr_ty_adjusted(base).kind()
                    && !def.is_enum()
                {
                    let field = &def.non_enum_variant().fields[self.types.field_index(e.hir_id)];
                    self.record(field.did, ident.span, "field");
                }
            }
            ExprKind::Struct(_, fields, _) => {
                if let ty::Adt(def, _) = self.types.expr_ty(e).kind()
                    && !def.is_enum()
                {
                    for field in fields {
                        let id =
                            def.non_enum_variant().fields[self.types.field_index(field.hir_id)].did;
                        self.record(id, field.ident.span, "init");
                    }
                }
            }
            _ => (),
        }
        intravisit::walk_expr(self, e);
    }
}

struct Audit;
impl rustc_driver::Callbacks for Audit {
    fn after_analysis<'tcx>(
        &mut self,
        _: &rustc_interface::interface::Compiler,
        tcx: TyCtxt<'tcx>,
    ) -> rustc_driver::Compilation {
        let dir = env::var_os("METAL_CALLS").expect("set METAL_CALLS to a fresh output directory");
        let package = env::var("CARGO_PKG_NAME").expect("Cargo Package");
        let file = fs::File::create_new(std::path::PathBuf::from(dir).join(format!(
            "{}-{}.tsv",
            tcx.crate_name(LOCAL_CRATE),
            std::process::id()
        )))
        .unwrap();
        let mut out = std::io::BufWriter::new(file);
        for owner in tcx.hir_body_owners() {
            if tcx.has_typeck_results(owner) {
                let types = tcx.typeck(owner);
                Calls {
                    tcx,
                    types,
                    package: &package,
                    out: &mut out,
                }
                .visit_body(tcx.hir_body_owned_by(owner));
            }
        }
        out.flush().unwrap();
        rustc_driver::Compilation::Continue
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args().skip(1).collect();
    rustc_driver::catch_with_exit_code(|| rustc_driver::compiler_entrypoint(&args, &mut Audit))
}
