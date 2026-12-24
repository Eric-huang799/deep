//! Reuse an already validated, private worker image. Reset data and budget on
//! every row, and copy the state out before invalidating any arena handles.
use super::*;

impl Engine {
    pub(crate) fn rows(
        &mut self,
        name: &str,
        mut state: Option<String>,
        lines: &[String],
    ) -> Result<String, (usize, Error)> {
        if self.backend != Backend::Verify {
            return Err((0, err("E_POLICY", "file tasks require both backends")));
        }
        let Some(variants) = self.variants.get(name) else {
            return Err((0, err("E_ENTRY", "unknown task entry").at(name)));
        };
        let signature = &variants[0].item.key.sig();
        let text = crate::data::ty("Text").ok_or_else(|| (0, err("E_TYPE", "Text unavailable")))?;
        let correct = if state.is_some() {
            signature.params == [text, text] && signature.ret == text
        } else {
            signature.params == [text]
        };
        if !correct {
            return Err((
                0,
                err("E_TYPE", "expected task(Text) or fold(Text, Text) -> Text").at(name),
            ));
        }
        let program: Map<_> = self
            .variants
            .iter()
            .map(|(n, v)| (n.clone(), &v[0].code))
            .collect();
        let image: jit::Image = self
            .variants
            .iter()
            .filter_map(|(n, v)| v[0].machine.as_ref().map(|m| (n.clone(), (&v[0].code, m))))
            .collect();
        let mut out = String::new();
        for (i, line) in lines.iter().enumerate() {
            let mut row = || -> DResult<()> {
                crate::data::reset_arena();
                let mut args = Vec::with_capacity(2);
                if let Some(previous) = &state {
                    args.push(crate::data::text_argument(previous)?);
                }
                args.push(crate::data::text_argument(line)?);
                let (mut left, mut right) = (FUEL, FUEL);
                let vm = bytecode::run(&program, name, args.clone(), &mut left);
                let native = jit::run(&image, name, args, &mut right);
                if vm != native || left != right {
                    return Err(err(
                        "E_BACKEND_MISMATCH",
                        "task result or instruction budget differs",
                    ));
                }
                let result = vm?;
                if state.is_some() {
                    state = Some(crate::data::host_text(result)?);
                } else {
                    out.push_str(&result.json());
                    out.push('\n');
                }
                Ok(())
            };
            row().map_err(|e| (i + 1, e.at(name)))?;
        }
        Ok(state.unwrap_or(out))
    }
}
