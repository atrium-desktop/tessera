//! Enforce product color ownership without rejecting runtime image/paint data.
use crate::{
    error::{Context, Result},
    workspace,
};
use syn::{
    Expr,
    visit::{self, Visit},
};

#[derive(Default)]
struct LiteralPaint(bool);

impl<'ast> Visit<'ast> for LiteralPaint {
    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !item.attrs.iter().any(|a| {
            a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|id| id == "test")
        }) {
            visit::visit_item_mod(self, item);
        }
    }
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if !item.attrs.iter().any(|a| a.path().is_ident("test")) {
            visit::visit_item_fn(self, item);
        }
    }
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let Expr::Path(path) = &*call.func {
            let mut parts = path.path.segments.iter().rev();
            if let (Some(method), Some(owner)) = (parts.next(), parts.next())
                && owner.ident == "Color"
                && (method.ident == "rgb" || method.ident == "rgba" || method.ident == "from_raw")
                && call
                    .args
                    .first()
                    .is_some_and(|arg| matches!(arg, Expr::Lit(_)))
            {
                self.0 = true;
            }
        }
        visit::visit_expr_call(self, call);
    }
}

pub(super) fn check() -> Result<()> {
    let crates = workspace::root().join("crates");
    let allowed = crates.join("tessera-design/src/colors.rs");
    for package in [
        "tessera",
        "tessera-design",
        "tessera-settings",
        "tessera-shell",
        "tessera-lock",
        "tessera-shell-client",
    ] {
        for file in workspace::rust_files(&crates.join(package).join("src"))? {
            if file == allowed {
                continue;
            }
            let source = std::fs::read_to_string(&file)?;
            if !source.contains("Color") {
                continue;
            }
            let tree = syn::parse_file(&source).with_context(|| workspace::display(&file))?;
            let mut paint = LiteralPaint::default();
            paint.visit_file(&tree);
            if paint.0 {
                return Err(format!(
                    "{} contains a product color literal. Use a semantic role from tessera-design",
                    workspace::display(&file)
                )
                .into());
            }
        }
    }
    Ok(())
}

#[test]
fn literals_are_distinct_from_media_and_test_fixtures() {
    for (src, expected) in [
        ("fn f(){optics_ui::Color :: rgba (0xff, 1, 2, a);}", true),
        ("fn f(){Color::rgb(image.r, image.g, image.b);}", false),
        ("#[cfg(test)] mod tests {fn f(){Color::rgb(0,0,0);}}", false),
        ("fn f(){Color::from_raw(0xff000000);}", true),
    ] {
        let mut paint = LiteralPaint::default();
        paint.visit_file(&syn::parse_file(src).unwrap());
        assert_eq!(paint.0, expected);
    }
}
