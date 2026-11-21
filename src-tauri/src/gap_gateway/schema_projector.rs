//! Post-processes `MutationPipeline` JSON outputs (`prost_types::Struct` -> GraphQL response)
//! to coerce integer `f64`s back to `i64` for GraphQL `Int` fields, unwrap root scalar/list/null
//! `{ "value": ... }` containers, and project requested GraphQL selection sets (Guardrail 5).

use apollo_compiler::executable::{Selection, SelectionSet};
use apollo_compiler::schema::{ExtendedType, Type};
use apollo_compiler::{ExecutableDocument, Name, Schema, ast::Value as AstValue};
use serde_json::{Map as JsonMap, Number as JsonNumber, Value as JsonValue};

/// Projects a raw `MutationPipeline` result value against the composed GraphQL `schema` field return
/// type and optional `selection_set` / `variables` / `document` fragment table.
pub fn project_mutation_result(
    schema: &Schema,
    return_type: &Type,
    raw: JsonValue,
    selection_set: Option<&SelectionSet>,
    document: Option<&ExecutableDocument>,
    variables: Option<&JsonMap<String, JsonValue>>,
) -> JsonValue {
    let unwrapped = unwrap_root_value_envelope(schema, return_type, raw);
    let typed = coerce_value_to_graphql_type(schema, return_type, unwrapped);
    match selection_set {
        Some(sel) if !sel.selections.is_empty() => {
            project_selection(schema, return_type, typed, sel, document, variables)
        }
        _ => typed,
    }
}

/// Unwraps the `{ "value": ... }` root wrapper emitted by `gap-ngc-sdk` for scalar/list/null mutation
/// responses without disturbing genuine object types that genuinely define a field named `value`.
#[must_use]
pub fn unwrap_root_value_envelope(schema: &Schema, return_type: &Type, raw: JsonValue) -> JsonValue {
    let JsonValue::Object(mut map) = raw else {
        return raw;
    };

    if map.len() != 1 || !map.contains_key("value") {
        return JsonValue::Object(map);
    }

    let named = unwrap_named_type(return_type);
    let has_object_field_named_value = schema
        .types
        .get(named.as_str())
        .is_some_and(|ext| match ext {
            ExtendedType::Object(obj) => obj.fields.contains_key("value"),
            ExtendedType::Interface(iface) => iface.fields.contains_key("value"),
            _ => false,
        });

    if !has_object_field_named_value {
        if let Some(inner) = map.remove("value") {
            return inner;
        }
    }

    JsonValue::Object(map)
}

/// Recursively coerces `f64` JSON numbers whose value is an exact integer (e.g. `42.0` from
/// `prost_types::Value::Kind::NumberValue`) back to `i64` for every GraphQL `Int` field.
#[must_use]
pub fn coerce_value_to_graphql_type(schema: &Schema, ty: &Type, value: JsonValue) -> JsonValue {
    match (ty, value) {
        (_, JsonValue::Null) => JsonValue::Null,
        (Type::NonNullNamed(name), val) | (Type::Named(name), val) => {
            coerce_named_value(schema, name, val)
        }
        (Type::NonNullList(inner), JsonValue::Array(items))
        | (Type::List(inner), JsonValue::Array(items)) => JsonValue::Array(
            items
                .into_iter()
                .map(|item| coerce_value_to_graphql_type(schema, inner, item))
                .collect(),
        ),
        (_, val) => val,
    }
}

fn coerce_named_value(schema: &Schema, type_name: &Name, value: JsonValue) -> JsonValue {
    match type_name.as_str() {
        "Int" => coerce_json_number_to_i64(value),
        _ => match (schema.types.get(type_name), value) {
            (Some(ExtendedType::Object(obj)), JsonValue::Object(mut map)) => {
                let keys: Vec<String> = map.keys().cloned().collect();
                for k in keys {
                    if let Some(field_def) = obj.fields.get(k.as_str()) {
                        if let Some(v) = map.remove(&k) {
                            let coerced = coerce_value_to_graphql_type(schema, &field_def.ty, v);
                            map.insert(k, coerced);
                        }
                    }
                }
                JsonValue::Object(map)
            }
            (Some(ExtendedType::Interface(iface)), JsonValue::Object(mut map)) => {
                let keys: Vec<String> = map.keys().cloned().collect();
                for k in keys {
                    if let Some(field_def) = iface.fields.get(k.as_str()) {
                        if let Some(v) = map.remove(&k) {
                            let coerced = coerce_value_to_graphql_type(schema, &field_def.ty, v);
                            map.insert(k, coerced);
                        }
                    }
                }
                JsonValue::Object(map)
            }
            (Some(ExtendedType::Union(union_ty)), JsonValue::Object(mut map)) => {
                for member in &union_ty.members {
                    if let Some(ExtendedType::Object(obj)) = schema.types.get(&member.name) {
                        let type_matches = map
                            .get("__typename")
                            .and_then(JsonValue::as_str)
                            .is_none_or(|tn| tn == member.name.as_str());
                        if type_matches {
                            let keys: Vec<String> = map.keys().cloned().collect();
                            for k in keys {
                                if let Some(field_def) = obj.fields.get(k.as_str()) {
                                    if let Some(v) = map.remove(&k) {
                                        let coerced =
                                            coerce_value_to_graphql_type(schema, &field_def.ty, v);
                                        map.insert(k, coerced);
                                    }
                                }
                            }
                            if map
                                .get("__typename")
                                .and_then(JsonValue::as_str)
                                .is_some()
                            {
                                break;
                            }
                        }
                    }
                }
                JsonValue::Object(map)
            }
            (_, val) => val,
        },
    }
}

fn coerce_json_number_to_i64(value: JsonValue) -> JsonValue {
    match value {
        JsonValue::Number(n) => {
            if n.as_i64().is_some() || n.as_u64().is_some() {
                return JsonValue::Number(n);
            }
            if let Some(f) = n.as_f64() {
                if f.is_finite()
                    && f.fract() == 0.0
                    && f >= -(2.0_f64.powi(63))
                    && f < 2.0_f64.powi(63)
                {
                    #[allow(clippy::cast_possible_truncation)]
                    let int_val = f as i64;
                    return JsonValue::Number(JsonNumber::from(int_val));
                }
            }
            JsonValue::Number(n)
        }
        other => other,
    }
}

fn project_selection(
    schema: &Schema,
    ty: &Type,
    value: JsonValue,
    selection_set: &SelectionSet,
    document: Option<&ExecutableDocument>,
    variables: Option<&JsonMap<String, JsonValue>>,
) -> JsonValue {
    match value {
        JsonValue::Null => JsonValue::Null,
        JsonValue::Array(items) => {
            let elem_ty = match ty {
                Type::List(inner) | Type::NonNullList(inner) => inner.as_ref(),
                other => other,
            };
            JsonValue::Array(
                items
                    .into_iter()
                    .map(|item| {
                        project_selection(
                            schema,
                            elem_ty,
                            item,
                            selection_set,
                            document,
                            variables,
                        )
                    })
                    .collect(),
            )
        }
        JsonValue::Object(obj_map) => {
            let concrete_type = unwrap_named_type(ty);
            let runtime_type = obj_map
                .get("__typename")
                .and_then(JsonValue::as_str)
                .unwrap_or(concrete_type.as_str());

            let mut selected = Vec::new();
            let mut visited_frags = std::collections::HashSet::new();
            collect_selected_fields(
                schema,
                &selection_set.selections,
                runtime_type,
                document,
                variables,
                &mut visited_frags,
                &mut selected,
            );

            let mut out = JsonMap::new();
            for field in selected {
                let resp_key = field.alias.as_ref().unwrap_or(&field.name).as_str();
                if field.name.as_str() == "__typename" {
                    out.insert(
                        resp_key.to_owned(),
                        JsonValue::String(runtime_type.to_owned()),
                    );
                    continue;
                }

                let raw_child = obj_map
                    .get(field.name.as_str())
                    .cloned()
                    .unwrap_or(JsonValue::Null);

                let child_ty = field_type_on_schema(schema, runtime_type, field.name.as_str())
                    .or_else(|| {
                        field_type_on_schema(schema, concrete_type.as_str(), field.name.as_str())
                    });

                let projected_child = if !field.selection_set.selections.is_empty() {
                    if let Some(cty) = child_ty {
                        project_selection(
                            schema,
                            cty,
                            raw_child,
                            &field.selection_set,
                            document,
                            variables,
                        )
                    } else {
                        raw_child
                    }
                } else if let Some(cty) = child_ty {
                    coerce_value_to_graphql_type(schema, cty, raw_child)
                } else {
                    raw_child
                };

                if let Some(existing) = out.get_mut(resp_key) {
                    merge_json_values(existing, projected_child);
                } else {
                    out.insert(resp_key.to_owned(), projected_child);
                }
            }
            JsonValue::Object(out)
        }
        scalar => scalar,
    }
}

fn merge_json_values(dst: &mut JsonValue, src: JsonValue) {
    match (dst, src) {
        (JsonValue::Object(d_map), JsonValue::Object(s_map)) => {
            for (k, v) in s_map {
                if let Some(existing) = d_map.get_mut(&k) {
                    merge_json_values(existing, v);
                } else {
                    d_map.insert(k, v);
                }
            }
        }
        (JsonValue::Array(d_arr), JsonValue::Array(s_arr)) if d_arr.len() == s_arr.len() => {
            for (d_item, s_item) in d_arr.iter_mut().zip(s_arr) {
                merge_json_values(d_item, s_item);
            }
        }
        (dst_slot, src_val) => {
            *dst_slot = src_val;
        }
    }
}

fn type_condition_matches(schema: &Schema, cond: &str, runtime_type: &str) -> bool {
    if cond == runtime_type {
        return true;
    }
    if let Some(ext) = schema.types.get(runtime_type) {
        let implements = match ext {
            ExtendedType::Object(obj) => obj
                .implements_interfaces
                .iter()
                .any(|iface| iface.as_str() == cond),
            ExtendedType::Interface(iface) => iface
                .implements_interfaces
                .iter()
                .any(|parent| parent.as_str() == cond),
            _ => false,
        };
        if implements {
            return true;
        }
    }
    if let Some(ExtendedType::Union(u)) = schema.types.get(cond) {
        if u.members.iter().any(|m| m.as_str() == runtime_type) {
            return true;
        }
    }
    false
}

fn collect_selected_fields<'a>(
    schema: &Schema,
    selections: &'a [Selection],
    runtime_type: &str,
    document: Option<&'a ExecutableDocument>,
    variables: Option<&JsonMap<String, JsonValue>>,
    visited_frags: &mut std::collections::HashSet<&'a str>,
    out: &mut Vec<&'a apollo_compiler::executable::Field>,
) {
    for sel in selections {
        match sel {
            Selection::Field(field) => {
                if eval_field_directives(&field.directives, variables) {
                    out.push(field.as_ref());
                }
            }
            Selection::InlineFragment(inline) => {
                if !eval_field_directives(&inline.directives, variables) {
                    continue;
                }
                let type_ok = inline
                    .type_condition
                    .as_ref()
                    .is_none_or(|cond| type_condition_matches(schema, cond.as_str(), runtime_type));
                if type_ok {
                    collect_selected_fields(
                        schema,
                        &inline.selection_set.selections,
                        runtime_type,
                        document,
                        variables,
                        visited_frags,
                        out,
                    );
                }
            }
            Selection::FragmentSpread(spread) => {
                if !eval_field_directives(&spread.directives, variables) {
                    continue;
                }
                let frag_name = spread.fragment_name.as_str();
                if let Some(doc) = document {
                    if let Some(frag) = doc.fragments.get(&spread.fragment_name) {
                        if type_condition_matches(
                            schema,
                            frag.type_condition().as_str(),
                            runtime_type,
                        ) && visited_frags.insert(frag_name)
                        {
                            collect_selected_fields(
                                schema,
                                &frag.selection_set.selections,
                                runtime_type,
                                document,
                                variables,
                                visited_frags,
                                out,
                            );
                            visited_frags.remove(frag_name);
                        }
                    }
                }
            }
        }
    }
}

fn eval_field_directives(
    directives: &apollo_compiler::ast::DirectiveList,
    variables: Option<&JsonMap<String, JsonValue>>,
) -> bool {
    for dir in directives {
        match dir.name.as_str() {
            "include" => {
                if let Some(arg) = dir.arguments.iter().find(|a| a.name.as_str() == "if") {
                    if !resolve_bool_arg(&arg.value, variables).unwrap_or(true) {
                        return false;
                    }
                }
            }
            "skip" => {
                if let Some(arg) = dir.arguments.iter().find(|a| a.name.as_str() == "if") {
                    if resolve_bool_arg(&arg.value, variables).unwrap_or(false) {
                        return false;
                    }
                }
            }
            _ => {}
        }
    }
    true
}

fn resolve_bool_arg(
    val: &AstValue,
    variables: Option<&JsonMap<String, JsonValue>>,
) -> Option<bool> {
    match val {
        AstValue::Boolean(b) => Some(*b),
        AstValue::Variable(name) => variables
            .and_then(|map| map.get(name.as_str()))
            .and_then(JsonValue::as_bool),
        _ => None,
    }
}

fn field_type_on_schema<'a>(
    schema: &'a Schema,
    type_name: &str,
    field_name: &str,
) -> Option<&'a Type> {
    match schema.types.get(type_name)? {
        ExtendedType::Object(obj) => obj.fields.get(field_name).map(|f| &f.ty),
        ExtendedType::Interface(iface) => iface.fields.get(field_name).map(|f| &f.ty),
        _ => None,
    }
}

fn unwrap_named_type(mut ty: &Type) -> &Name {
    loop {
        match ty {
            Type::Named(n) | Type::NonNullNamed(n) => return n,
            Type::List(inner) | Type::NonNullList(inner) => ty = inner.as_ref(),
        }
    }
}
