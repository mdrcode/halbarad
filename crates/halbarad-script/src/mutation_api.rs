//! Luau bindings for line mutation.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use halbarad_transcript::{Annotation, AnnotationNumber, AnnotationRender, AnnotationValue};
use mlua::{Table, UserData, UserDataMethods, Value};

use crate::line::{LineMutation, StyleSpan};

pub(crate) struct LineMutationHandle {
    mutation: Rc<RefCell<LineMutation>>,
    is_prompt: bool,
    match_span: Option<Range<usize>>,
}

impl LineMutationHandle {
    pub(crate) fn new(
        mutation: Rc<RefCell<LineMutation>>,
        is_prompt: bool,
        match_span: Option<Range<usize>>,
    ) -> Self {
        Self {
            mutation,
            is_prompt,
            match_span,
        }
    }

    fn reject_prompt() -> mlua::Result<bool> {
        tracing::warn!("line mutation ignored on prompt");
        Ok(false)
    }
}

impl UserData for LineMutationHandle {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("is_prompt", |_, this, ()| Ok(this.is_prompt));

        methods.add_method("gag", |_, this, ()| {
            if this.is_prompt {
                return Self::reject_prompt();
            }
            this.mutation.borrow_mut().gag = true;
            Ok(true)
        });

        methods.add_method("replace", |_, this, text: String| {
            if this.is_prompt {
                return Self::reject_prompt();
            }
            this.mutation.borrow_mut().rewrite = Some(text);
            Ok(true)
        });

        methods.add_method("append", |_, this, text: String| {
            if this.is_prompt {
                return Self::reject_prompt();
            }
            this.mutation.borrow_mut().appends.push(text);
            Ok(true)
        });

        methods.add_method("style", |_, this, style: Table| {
            if this.is_prompt {
                return Self::reject_prompt();
            }
            let sgr = style_to_sgr(&style)?;
            this.mutation
                .borrow_mut()
                .styles
                .push(StyleSpan { range: None, sgr });
            Ok(true)
        });

        methods.add_method("style_match", |_, this, style: Table| {
            if this.is_prompt {
                return Self::reject_prompt();
            }
            let Some(range) = this.match_span.clone() else {
                return Ok(false);
            };
            let sgr = style_to_sgr(&style)?;
            this.mutation.borrow_mut().styles.push(StyleSpan {
                range: Some(range),
                sgr,
            });
            Ok(true)
        });

        methods.add_method("annotate", |_, this, table: Table| {
            if this.is_prompt {
                return Self::reject_prompt();
            }
            let annotation = parse_annotation(&table)?;
            this.mutation.borrow_mut().annotations.push(annotation);
            Ok(true)
        });
    }
}

pub(crate) fn parse_annotation(table: &Table) -> mlua::Result<Annotation> {
    let kind = table
        .get::<Option<String>>("kind")?
        .ok_or_else(|| mlua::Error::runtime("annotation.kind is required"))?;
    if kind.trim().is_empty() {
        return Err(mlua::Error::runtime("annotation.kind must not be empty"));
    }
    let text = table.get::<Option<String>>("text")?;
    let value = annotation_value(table.get::<Value>("value")?)?;
    let render = match table.get::<Value>("render")? {
        Value::Nil => None,
        Value::Table(render) => parse_render(&render)?,
        _ => {
            return Err(mlua::Error::runtime("annotation.render must be a table"));
        }
    };
    Ok(Annotation {
        kind,
        text,
        value,
        render,
    })
}

fn parse_render(table: &Table) -> mlua::Result<Option<AnnotationRender>> {
    if table.is_empty() {
        return Ok(None);
    }
    let format = table
        .get::<Option<String>>("format")?
        .ok_or_else(|| mlua::Error::runtime("annotation.render.format is required"))?;
    if format.trim().is_empty() {
        return Err(mlua::Error::runtime(
            "annotation.render.format must not be empty",
        ));
    }
    let text = table.get::<Option<String>>("text")?;
    let value = annotation_value(table.get::<Value>("value")?)?;
    Ok(Some(AnnotationRender {
        format,
        text,
        value,
    }))
}

fn annotation_value(value: Value) -> mlua::Result<Option<AnnotationValue>> {
    match value {
        Value::Nil => Ok(None),
        Value::Integer(value) => Ok(Some(AnnotationValue::Number(AnnotationNumber::from_i64(
            value,
        )))),
        Value::Number(value) => AnnotationNumber::from_f64(value)
            .map(AnnotationValue::Number)
            .map(Some)
            .ok_or_else(|| mlua::Error::runtime("annotation value must be finite")),
        Value::String(value) => Ok(Some(AnnotationValue::String(
            value.to_string_lossy().to_string(),
        ))),
        Value::Boolean(value) => Ok(Some(AnnotationValue::Bool(value))),
        _ => Err(mlua::Error::runtime(
            "annotation value must be a number, string, or boolean",
        )),
    }
}

fn style_to_sgr(style: &Table) -> mlua::Result<String> {
    let mut sgr = String::new();

    if let Some(fg) = style.get::<Option<String>>("fg")? {
        sgr.push_str(&color_sgr(&fg, false)?);
    }
    if let Some(bg) = style.get::<Option<String>>("bg")? {
        sgr.push_str(&color_sgr(&bg, true)?);
    }
    for (name, code) in [
        ("bold", "1"),
        ("dim", "2"),
        ("italic", "3"),
        ("underline", "4"),
        ("reverse", "7"),
    ] {
        if style.get::<Option<bool>>(name)?.unwrap_or(false) {
            sgr.push_str("\x1b[");
            sgr.push_str(code);
            sgr.push('m');
        }
    }

    if sgr.is_empty() {
        return Err(mlua::Error::runtime("style table has no attributes"));
    }
    Ok(sgr)
}

fn color_sgr(value: &str, background: bool) -> mlua::Result<String> {
    let value = value.trim();
    if value.eq_ignore_ascii_case("default") {
        return Ok(if background { "\x1b[49m" } else { "\x1b[39m" }.to_owned());
    }

    if let Some(hex) = value.strip_prefix('#') {
        if hex.len() != 6 || !hex.is_ascii() {
            return Err(mlua::Error::runtime(format!("invalid color: {value}")));
        }
        let red = u8::from_str_radix(&hex[0..2], 16)
            .map_err(|_| mlua::Error::runtime(format!("invalid color: {value}")))?;
        let green = u8::from_str_radix(&hex[2..4], 16)
            .map_err(|_| mlua::Error::runtime(format!("invalid color: {value}")))?;
        let blue = u8::from_str_radix(&hex[4..6], 16)
            .map_err(|_| mlua::Error::runtime(format!("invalid color: {value}")))?;
        let layer = if background { 48 } else { 38 };
        return Ok(format!("\x1b[{layer};2;{red};{green};{blue}m"));
    }

    let code = match value.to_ascii_lowercase().as_str() {
        "black" => 0,
        "red" => 1,
        "green" => 2,
        "yellow" => 3,
        "blue" => 4,
        "magenta" => 5,
        "cyan" => 6,
        "white" => 7,
        "bright black" | "bright-black" => 8,
        "bright red" | "bright-red" => 9,
        "bright green" | "bright-green" => 10,
        "bright yellow" | "bright-yellow" => 11,
        "bright blue" | "bright-blue" => 12,
        "bright magenta" | "bright-magenta" => 13,
        "bright cyan" | "bright-cyan" => 14,
        "bright white" | "bright-white" => 15,
        _ => return Err(mlua::Error::runtime(format!("invalid color: {value}"))),
    };
    let base = if background { 40 } else { 30 };
    let code = if code >= 8 {
        base + 60 + (code - 8)
    } else {
        base + code
    };
    Ok(format!("\x1b[{code}m"))
}
