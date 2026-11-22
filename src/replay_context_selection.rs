use baby_js::{Context, Control, Value, Vm, VmResult};

use crate::types::Document;

pub(super) fn call(
    context: &Context,
    document: &mut Document,
    operation: &str,
    args: &[Value],
) -> VmResult<Value, Value> {
    let number = |index: usize| match args.get(index) {
        Some(Value::Number(value)) => Ok(*value),
        _ => Err(Control::Bail("invalid selection binding number".into())),
    };
    let id = |index| number(index).map(|value| value as u32);
    let offset = |index| number(index).map(|value| value as usize);
    let boolean = |index| matches!(args.get(index), Some(Value::Bool(true)));
    let node = |id: Option<u32>| id.map_or(Value::Null, |id| Value::Number(f64::from(id)));
    let count =
        |count: Option<usize>| count.map_or(Value::Null, |count| Value::Number(count as f64));
    let text = |text: String| Value::String(text.into());
    let pair = |boundary: Option<(u32, usize)>| {
        boundary.map_or(Value::Null, |(id, offset)| {
            context.create_array(vec![node(Some(id)), count(Some(offset))])
        })
    };
    Ok(match operation {
        "newRange" => node(Some(document.create_range())),
        "startContainer" => node(document.range_start_container(id(0)?)),
        "endContainer" => node(document.range_end_container(id(0)?)),
        "startOffset" => count(document.range_start_offset(id(0)?)),
        "endOffset" => count(document.range_end_offset(id(0)?)),
        "commonAncestor" => node(document.common_ancestor_container(id(0)?)),
        "collapsed" => Value::Bool(document.range_collapsed(id(0)?)),
        "string" => text(document.range_to_string(id(0)?)),
        "clone" => node(document.range_clone(id(0)?)),
        "collapse" => {
            document.range_collapse(id(0)?, boolean(1));
            Value::Undefined
        }
        "setStart" => Value::Bool(document.range_set_start(id(0)?, id(1)?, offset(2)?)),
        "setEnd" => Value::Bool(document.range_set_end(id(0)?, id(1)?, offset(2)?)),
        "setStartBefore" => Value::Bool(document.range_set_start_before(id(0)?, id(1)?)),
        "setStartAfter" => Value::Bool(document.range_set_start_after(id(0)?, id(1)?)),
        "setEndBefore" => Value::Bool(document.range_set_end_before(id(0)?, id(1)?)),
        "setEndAfter" => Value::Bool(document.range_set_end_after(id(0)?, id(1)?)),
        "selectNode" => Value::Bool(document.range_select_node(id(0)?, id(1)?)),
        "selectNodeContents" => Value::Bool(document.range_select_node_contents(id(0)?, id(1)?)),
        "compareBoundaryPoints" => document
            .compare_boundary_points(id(0)?, id(1)? as u16, id(2)?)
            .map_or(Value::Null, |order| Value::Number(f64::from(order))),
        "comparePoint" => document
            .range_compare_point(id(0)?, id(1)?, offset(2)?)
            .map_or(Value::Null, |order| Value::Number(f64::from(order))),
        "isPointInRange" => Value::Bool(document.is_point_in_range(id(0)?, id(1)?, offset(2)?)),
        "intersectsNode" => Value::Bool(document.range_intersects_node(id(0)?, id(1)?)),
        "cloneContents" => node(document.clone_contents(id(0)?)),
        "extractContents" => node(document.extract_contents(id(0)?)),
        "deleteContents" => {
            document.delete_contents(id(0)?);
            Value::Undefined
        }
        "insertNode" => Value::Bool(document.insert_node(id(0)?, id(1)?)),
        "surroundContents" => Value::Bool(document.surround_contents(id(0)?, id(1)?)),
        "rangeCount" => count(Some(document.selection_range_count())),
        "getRangeAt" => node(document.selection_get_range_at(offset(0)?)),
        "anchor" => pair(document.selection_anchor()),
        "focus" => pair(document.selection_focus()),
        "isCollapsed" => Value::Bool(document.selection_is_collapsed()),
        "type" => Value::String(document.selection_type().into()),
        "direction" => Value::String(document.selection_api_direction().into()),
        "addRange" => {
            document.selection_add_range(id(0)?);
            Value::Undefined
        }
        "removeRange" => Value::Bool(document.selection_remove_range(id(0)?)),
        "removeAllRanges" => {
            document.selection_remove_all_ranges();
            Value::Undefined
        }
        "collapseSelection" => Value::Bool(document.selection_collapse(id(0)?, offset(1)?)),
        "collapseToStart" => Value::Bool(document.selection_collapse_to_start()),
        "collapseToEnd" => Value::Bool(document.selection_collapse_to_end()),
        "extend" => Value::Bool(document.selection_extend(id(0)?, offset(1)?)),
        "setBaseAndExtent" => Value::Bool(document.selection_set_base_and_extent(
            id(0)?,
            offset(1)?,
            id(2)?,
            offset(3)?,
        )),
        "selectAllChildren" => Value::Bool(document.selection_select_all_children(id(0)?)),
        "deleteFromDocument" => {
            document.selection_delete_from_document();
            Value::Undefined
        }
        "containsNode" => Value::Bool(document.selection_contains_node(id(0)?, boolean(1))),
        "selectionString" => text(document.selection_to_string()),
        _ => {
            return Err(Control::Bail(format!(
                "unknown selection operation {operation}"
            )));
        }
    })
}
