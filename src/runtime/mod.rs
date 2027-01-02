//! What compiled code can call.
//!
//! `rt.rs` and `library.rs` are not part of the compiler: their source is embedded here and
//! compiled into every executable by [`crate::driver`]. The table below must
//! match the signatures in these files.

use crate::ir::instruction::Ty::{self, *};
use crate::semantic::typed::Type;

pub const SOURCE: &str = concat!(include_str!("rt.rs"), include_str!("alloc.rs"), include_str!("hash.rs"), include_str!("exceptions.rs"), include_str!("text.rs"), include_str!("unicode.rs"), include_str!("mixed.rs"), include_str!("codecs.rs"), include_str!("bytes.rs"), include_str!("bigint.rs"), include_str!("complex.rs"), include_str!("library.rs"), include_str!("regex.rs"), include_str!("patterns.rs"), include_str!("json.rs"), include_str!("copying.rs"), include_str!("hashes.rs"), include_str!("tools.rs"), include_str!("tasks.rs"), include_str!("system.rs"), include_str!("builtins.rs"), include_str!("finalizers.rs"));

/// The part that is only in modules for CPython.
pub const PYTHON_SOURCE: &str = include_str!("python.rs");

#[derive(Debug, PartialEq)]
pub struct RuntimeFn {
    pub name: &'static str,
    pub params: &'static [Ty],
    pub ret: Option<Ty>,
    /// Whether there can be a pending exception after a call.
    pub raises: bool,
}

macro_rules! runtime {
    ($($id:ident = $name:literal ($($param:ident),*) $(-> $ret:ident)? $(or $error:ident)?;)*) => {
        $(pub static $id: RuntimeFn = RuntimeFn {
            name: $name,
            params: &[$($param),*],
            ret: runtime!(@ret $($ret)?),
            raises: runtime!(@raises $($error)?),
        };)*
    };
    (@raises) => { false };
    (@raises error) => { true };
    (@ret) => { None };
    (@ret $ret:ident) => { Some($ret) };
}

// A trailing I64 is a source line number unless noted otherwise. Functions that
// can fail, or call methods of the program, are marked with `or error`.
runtime! {
    // Mixed values. The first argument is the kind of the second one, which this
    // takes over.
    MIXED_NEW = "py_mixed_new"(I64, I64) -> Ptr;
    // For a number that replaces the first argument in a variable.
    MIXED_RENEW = "py_mixed_renew"(Ptr, I64, I64) -> Ptr;
    MIXED_RELEASE = "py_mixed_release"(Ptr);
    MIXED_TO_STR = "py_mixed_to_str"(Ptr) -> Ptr or error;
    MIXED_TYPE_NAME = "py_mixed_type_name"(Ptr) -> Ptr;
    MIXED_TRUTHY = "py_mixed_truthy"(Ptr, I64) -> Bool or error;
    MIXED_FAIL = "py_mixed_fail"(Ptr, Ptr, I64);
    LIST_SUM_MIXED = "py_list_sum_mixed"(Ptr, I64) -> Ptr or error;
    // Two values with their kinds, and the operator.
    VALUES_COMPARE = "py_values_compare"(I64, I64, I64, I64, I64, I64) -> Bool or error;
    PRINT_INT = "py_print_int"(I64);
    PRINT_FLOAT = "py_print_float"(F64);
    PRINT_BOOL = "py_print_bool"(Bool);
    PRINT_STR = "py_print_str"(Ptr);
    INT_TO_STR = "py_int_to_str"(I64) -> Ptr;
    FLOAT_TO_STR = "py_float_to_str"(F64) -> Ptr;
    BOOL_TO_STR = "py_bool_to_str"(Bool) -> Ptr;
    RETAIN = "py_retain"(Ptr);
    RETAIN_OR_NONE = "py_retain_or_none"(Ptr);
    RELEASE = "py_release"(Ptr);
    // Raises an error with a given text.
    FAIL = "py_fail"(Ptr, I64);
    // Takes ownership of its first argument. All others borrow theirs.
    STR_APPEND = "py_str_append"(Ptr, Ptr) -> Ptr;
    // Only for strings that have one owner.
    STR_APPEND_INT = "py_str_append_int"(Ptr, I64) -> Ptr;
    // An empty string that can grow in place. The argument is a size hint.
    STR_BUFFER = "py_str_buffer"(I64) -> Ptr;
    STR_REPR = "py_str_repr"(Ptr) -> Ptr;
    BYTES_REPR = "py_bytes_repr"(Ptr) -> Ptr;
    BYTES_TO_TEXT = "py_bytes_to_text"(Ptr, Bool) -> Ptr;
    BYTES_FROM_TEXT = "py_bytes_from_text"(Ptr) -> Ptr;
    BYTES_LIST = "py_bytes_list"(Ptr) -> Ptr;
    BYTES_SOME_LIST = "py_bytes_some_list"(Ptr, I64) -> Ptr or error;
    BYTES_TUPLE = "py_bytes_tuple"(Ptr) -> Ptr;
    BYTES_ITEMS = "py_bytes_items"(Ptr) -> Ptr;
    BYTES_OF_LIST = "py_bytes_of_list"(Ptr, I64) -> Ptr or error;
    BYTES_OF_INT = "py_bytes_of_int"(I64, I64) -> Ptr or error;
    BYTES_ZEROS = "py_bytes_zeros"(I64, I64) -> Ptr or error;
    BYTES_INDEX = "py_bytes_index"(Ptr, I64, I64) -> I64 or error;
    BYTES_IS_ASCII = "py_bytes_is_ascii"(Ptr) -> Bool;
    BYTES_HEX = "py_bytes_hex"(Ptr) -> Ptr;
    BYTES_FROM_HEX = "py_bytes_from_hex"(Ptr, I64) -> Ptr or error;
    // (bytes, encoding, what to do with errors)
    BYTES_DECODE = "py_bytes_decode"(Ptr, Ptr, Ptr, I64) -> Ptr or error;
    STR_ENCODE = "py_str_encode"(Ptr, Ptr, Ptr, I64) -> Ptr or error;
    // Big integers. They count references on their own, see `bigint.rs`.
    BIG_RETAIN = "py_big_retain"(Ptr);
    BIG_RELEASE = "py_big_release"(Ptr);
    BIG_FROM_INT = "py_big_from_int"(I64) -> Ptr;
    // The second argument says what happens if it does not fit.
    BIG_TO_INT = "py_big_to_int"(Ptr, I64, I64) -> I64 or error;
    BIG_TO_FLOAT = "py_big_to_float"(Ptr, I64) -> F64 or error;
    FLOAT_TO_BIG = "py_float_to_big"(F64, I64) -> Ptr or error;
    BIG_TO_STR = "py_big_to_str"(Ptr) -> Ptr or error;
    STR_TO_BIG = "py_str_to_big"(Ptr, I64, I64) -> Ptr or error;
    FORMAT_BIG = "py_format_big"(Ptr, Ptr, I64) -> Ptr or error;
    BIG_ADD = "py_big_add"(Ptr, Ptr) -> Ptr;
    BIG_SUB = "py_big_sub"(Ptr, Ptr) -> Ptr;
    BIG_MUL = "py_big_mul"(Ptr, Ptr) -> Ptr;
    BIG_FLOOR_DIV = "py_big_floor_div"(Ptr, Ptr, I64) -> Ptr or error;
    BIG_MOD = "py_big_mod"(Ptr, Ptr, I64) -> Ptr or error;
    BIG_POW = "py_big_pow"(Ptr, Ptr, I64) -> Ptr or error;
    BIG_SHL = "py_big_shl"(Ptr, Ptr, I64) -> Ptr or error;
    BIG_SHR = "py_big_shr"(Ptr, Ptr, I64) -> Ptr or error;
    BIG_AND = "py_big_and"(Ptr, Ptr) -> Ptr;
    BIG_OR = "py_big_or"(Ptr, Ptr) -> Ptr;
    BIG_XOR = "py_big_xor"(Ptr, Ptr) -> Ptr;
    BIG_DIV = "py_big_div"(Ptr, Ptr, I64) -> F64 or error;
    BIG_NEG = "py_big_neg"(Ptr) -> Ptr;
    BIG_ABS = "py_big_abs"(Ptr) -> Ptr;
    BIG_COMPARE = "py_big_compare"(Ptr, Ptr) -> I64;
    BIG_INT_COMPARE = "py_big_int_compare"(Ptr, I64) -> I64;
    BIG_FLOAT_COMPARE = "py_big_float_compare"(Ptr, F64, I64) -> Bool;
    BIG_POW_MOD = "py_big_pow_mod"(Ptr, Ptr, Ptr, I64) -> Ptr or error;
    // The bits needed, or those that are 1.
    BIG_BITS = "py_big_bits"(Ptr, Bool) -> I64;
    BIG_TO_BYTES = "py_big_to_bytes"(Ptr, I64, Ptr, Bool, I64) -> Ptr or error;
    BIG_FROM_BYTES = "py_big_from_bytes"(Ptr, Ptr, Bool, I64) -> Ptr or error;
    COMPLEX_NEW = "py_complex_new"(F64, F64) -> Ptr;
    // The second argument says which part.
    COMPLEX_PART = "py_complex_part"(Ptr, I64, I64) -> F64 or error;
    // The third argument is the operator.
    COMPLEX_OP = "py_complex_op"(Ptr, Ptr, I64, I64) -> Ptr or error;
    COMPLEX_NEG = "py_complex_neg"(Ptr, Bool) -> Ptr;
    COMPLEX_TRUTHY = "py_complex_truthy"(Ptr) -> Bool;
    STR_TO_COMPLEX = "py_str_to_complex"(Ptr, I64) -> Ptr or error;
    FORMAT_COMPLEX = "py_format_complex"(Ptr, Ptr, I64) -> Ptr or error;
    LIST_SUM_COMPLEX = "py_list_sum_complex"(Ptr, I64) -> Ptr or error;
    // Two values, each after its kind.
    KINDS_EQUAL = "py_kinds_equal"(I64, I64, I64, I64) -> Bool;
    LIST_SUM_BIG = "py_list_sum_big"(Ptr, I64) -> Ptr or error;
    // The second argument is the format.
    FORMAT_INT = "py_format_int"(I64, Ptr, I64) -> Ptr or error;
    FORMAT_FLOAT = "py_format_float"(F64, Ptr, I64) -> Ptr or error;
    FORMAT_BOOL = "py_format_bool"(Bool, Ptr, I64) -> Ptr or error;
    FORMAT_STR = "py_format_str"(Ptr, Ptr, I64) -> Ptr or error;
    STR_REPEAT = "py_str_repeat"(Ptr, I64, I64) -> Ptr or error;
    STR_LEN = "py_str_len"(Ptr) -> I64;
    STR_TRUTHY = "py_str_truthy"(Ptr) -> Bool;
    // Returns -1, 0 or 1.
    STR_COMPARE = "py_str_compare"(Ptr, Ptr) -> I64;
    // The last argument is a `CompareOp` as an integer.
    INT_FLOAT_COMPARE = "py_int_float_compare"(I64, F64, I64) -> Bool;
    INT_DIV = "py_int_div"(I64, I64, I64) -> F64 or error;
    INT_FLOOR_DIV = "py_int_floor_div"(I64, I64, I64) -> I64 or error;
    INT_MOD = "py_int_mod"(I64, I64, I64) -> I64 or error;
    INT_POW = "py_int_pow"(I64, I64, I64) -> I64 or error;
    INT_SHL = "py_int_shl"(I64, I64, I64) -> I64 or error;
    INT_SHR = "py_int_shr"(I64, I64, I64) -> I64 or error;
    // (base, exponent, modulus)
    ROUND_FLOAT = "py_round_float"(F64, I64) -> Ptr or error;
    FLOAT_RATIO = "py_float_ratio"(F64, Bool, I64) -> Ptr or error;
    FLOAT_IS_INTEGER = "py_float_is_integer"(F64) -> Bool;
    // The second argument is the number of digits.
    ROUND_FLOAT_TO = "py_round_float_to"(F64, I64, I64) -> F64 or error;
    ROUND_INT = "py_round_int"(Ptr, I64) -> Ptr;
    // The second argument is the base.
    STR_TO_FLOAT = "py_str_to_float"(Ptr, I64) -> F64 or error;
    ORD = "py_ord"(Ptr, I64) -> I64 or error;
    CHR = "py_chr"(I64, I64) -> Ptr or error;
    INPUT = "py_input"(Ptr, I64) -> Ptr or error;
    FLOAT_DIV = "py_float_div"(F64, F64, I64) -> F64 or error;
    FLOAT_FLOOR_DIV = "py_float_floor_div"(F64, F64, I64) -> F64 or error;
    FLOAT_MOD = "py_float_mod"(F64, F64, I64) -> F64 or error;
    FLOAT_POW = "py_float_pow"(F64, F64, I64) -> F64 or error;
    FLOAT_TO_INT = "py_float_to_int"(F64, I64) -> I64 or error;
    RANGE_LEN = "py_range_len"(I64, I64, I64, I64) -> I64 or error;
    // The last value of a range, given its start, step and length.
    RANGE_LAST = "py_range_last"(I64, I64, I64) -> I64;
    // List items are passed as 64 bits. The first argument is the kind of the
    // items, see `Lowering::kind`; the second is the expected length.
    LIST_NEW = "py_list_new"(I64, I64) -> Ptr;
    LIST_RELEASE = "py_list_release"(Ptr);
    // Takes ownership of the item.
    LIST_APPEND = "py_list_append"(Ptr, I64);
    LIST_POP = "py_list_pop"(Ptr, I64, I64) -> I64 or error;
    LIST_EXTEND = "py_list_extend"(Ptr, Ptr);
    LIST_CONCAT = "py_list_concat"(Ptr, Ptr) -> Ptr;
    LIST_REPEAT = "py_list_repeat"(Ptr, I64, I64) -> Ptr or error;
    LIST_SLICE = "py_list_slice"(Ptr, I64, I64) -> Ptr;
    // The bounds, the step, and which bounds were omitted: 1 for the lower one
    // plus 2 for the upper one.
    LIST_SLICE_STEP = "py_list_slice_step"(Ptr, I64, I64, I64, I64, I64) -> Ptr or error;
    STR_SLICE_STEP = "py_str_slice_step"(Ptr, I64, I64, I64, I64, I64) -> Ptr or error;
    LIST_ANY = "py_list_any"(Ptr, I64) -> Bool or error;
    LIST_ALL = "py_list_all"(Ptr, I64) -> Bool or error;
    LIST_REVERSED = "py_list_reversed"(Ptr) -> Ptr;
    LIST_EQUAL = "py_list_equal"(Ptr, Ptr) -> Bool or error;
    // The third argument is a `CompareOp`, as above.
    LIST_COMPARE = "py_list_compare"(Ptr, Ptr, I64, I64) -> Bool or error;
    // Checks that a list has as many items as there are targets.
    LIST_UNPACK = "py_list_unpack"(Ptr, I64, I64) or error;
    // Checks that a list has at least so many items.
    LIST_UNPACK_REST = "py_list_unpack_rest"(Ptr, I64, I64) or error;
    LIST_CONTAINS = "py_list_contains"(Ptr, I64) -> Bool or error;
    LIST_TO_STR = "py_list_to_str"(Ptr) -> Ptr or error;
    LIST_PRINT = "py_list_print"(Ptr) or error;
    STR_CONTAINS = "py_str_contains"(Ptr, Ptr) -> Bool;
    STR_CHAR = "py_str_char"(Ptr, I64) -> Ptr;
    STR_INDEX = "py_str_index"(Ptr, I64, I64) -> Ptr or error;
    STR_SLICE = "py_str_slice"(Ptr, I64, I64) -> Ptr;
    STR_UPPER = "py_str_upper"(Ptr) -> Ptr;
    STR_LOWER = "py_str_lower"(Ptr) -> Ptr;
    STR_STRIP = "py_str_strip"(Ptr, I64) -> Ptr;
    // See the functions for what the numbers mean.
    STR_CASE = "py_str_case"(Ptr, I64) -> Ptr;
    STR_IS = "py_str_is"(Ptr, I64) -> Bool;
    STR_STRIP_OF = "py_str_strip_of"(Ptr, Ptr, I64) -> Ptr;
    STR_SPLIT = "py_str_split"(Ptr, I64, Bool) -> Ptr;
    STR_SPLIT_ON = "py_str_split_on"(Ptr, Ptr, I64, Bool, I64) -> Ptr or error;
    STR_LINES = "py_str_lines"(Ptr, Bool) -> Ptr;
    STR_PARTITION = "py_str_partition"(Ptr, Ptr, Bool, I64) -> Ptr or error;
    STR_JOIN = "py_str_join"(Ptr, Ptr, I64) -> Ptr or error;
    STR_REPLACE = "py_str_replace"(Ptr, Ptr, Ptr, I64) -> Ptr;
    STR_REMOVE = "py_str_remove"(Ptr, Ptr, Bool) -> Ptr;
    STR_STARTS_WITH = "py_str_starts_with"(Ptr, Ptr) -> Bool;
    STR_ENDS_WITH = "py_str_ends_with"(Ptr, Ptr) -> Bool;
    // (string, tuple of parts, start, end, whether they are suffixes)
    STR_MATCHES = "py_str_matches"(Ptr, Ptr, I64, I64, Bool) -> Bool;
    STR_EXPAND_TABS = "py_str_expand_tabs"(Ptr, I64) -> Ptr;
    STR_CASEFOLD = "py_str_casefold"(Ptr) -> Ptr;
    STR_TRANSLATE = "py_str_translate"(Ptr, Ptr, I64) -> Ptr or error;
    // (format, tuple of values, what they are, whether it is `format_map`)
    STR_FORMAT = "py_str_format"(Ptr, Ptr, Ptr, Bool, I64) -> Ptr or error;
    STR_FIND = "py_str_find"(Ptr, Ptr, I64, I64, I64, I64) -> I64 or error;
    STR_COUNT = "py_str_count"(Ptr, Ptr, I64, I64) -> I64;
    STR_PAD = "py_str_pad"(Ptr, I64, Ptr, I64, I64) -> Ptr or error;
    STR_ZEROS = "py_str_zeros"(Ptr, I64) -> Ptr;
    // The second argument is a tuple with the values.
    STR_PERCENT = "py_str_percent"(Ptr, Ptr, I64) -> Ptr or error;
    BYTES_PERCENT = "py_bytes_percent"(Ptr, Ptr, I64) -> Ptr or error;
    STR_CHARS = "py_str_chars"(Ptr) -> Ptr;
    LIST_SORT = "py_list_sort"(Ptr, Bool, I64) or error;
    LIST_SORTED = "py_list_sorted"(Ptr, Bool, I64) -> Ptr or error;
    // The second argument holds the keys to sort by or to compare.
    LIST_SORT_BY = "py_list_sort_by"(Ptr, Ptr, Bool, I64) or error;
    LIST_SORTED_BY = "py_list_sorted_by"(Ptr, Ptr, Bool, I64) -> Ptr or error;
    LIST_EXTREME_BY = "py_list_extreme_by"(Ptr, Ptr, Bool, I64) -> I64 or error;
    LIST_REVERSE = "py_list_reverse"(Ptr);
    LIST_INSERT = "py_list_insert"(Ptr, I64, I64);
    LIST_REMOVE = "py_list_remove"(Ptr, I64, I64) or error;
    LIST_INDEX = "py_list_index"(Ptr, I64, I64) -> I64 or error;
    LIST_COUNT = "py_list_count"(Ptr, I64) -> I64 or error;
    LIST_CLEAR = "py_list_clear"(Ptr);
    LIST_COPY = "py_list_copy"(Ptr) -> Ptr;
    LIST_DELETE = "py_list_delete"(Ptr, I64, I64) or error;
    LIST_SUM_INT = "py_list_sum_int"(Ptr, I64) -> I64 or error;
    LIST_SUM_FLOAT = "py_list_sum_float"(Ptr, I64) -> F64 or error;
    LIST_EXTREME = "py_list_extreme"(Ptr, Bool, I64) -> I64 or error;
    // The first argument is the kind of the value.
    HASH = "py_hash"(I64, I64) -> I64 or error;
    ID = "py_id"(I64, I64) -> I64;
    // The flag says whether the names of the functions around it belong to it.
    GENERATOR_NAME = "py_generator_name"(Ptr, I64, I64) -> Ptr or error;
    GENERATOR_STATE = "py_generator_state"(Ptr, I64) -> I64 or error;
    // Dict keys and values are passed like list items. Looking for a key that is
    // an object can call methods of the program, and fail, see
    // `Lowering::check_key`. The first argument
    // holds the kinds of both, see `dict_kind` in the lowering.
    DICT_NEW = "py_dict_new"(I64, I64) -> Ptr;
    DICT_RELEASE = "py_dict_release"(Ptr);
    // These two return the address of a value.
    DICT_ITEM = "py_dict_item"(Ptr, I64, I64) -> Ptr or error;
    DICT_SLOT = "py_dict_slot"(Ptr, I64) -> Ptr;
    DICT_NEXT = "py_dict_next"(Ptr, I64, I64, I64) -> I64 or error;
    // These two return borrowed values.
    DICT_ENTRY_KEY = "py_dict_entry_key"(Ptr, I64) -> I64;
    DICT_ENTRY_VALUE = "py_dict_entry_value"(Ptr, I64) -> I64;
    DICT_CONTAINS = "py_dict_contains"(Ptr, I64) -> Bool;
    DICT_EQUAL = "py_dict_equal"(Ptr, Ptr) -> Bool or error;
    DICT_GET = "py_dict_get"(Ptr, I64, I64) -> I64;
    DICT_POP = "py_dict_pop"(Ptr, I64, I64) -> I64 or error;
    DICT_POP_ITEM = "py_dict_pop_item"(Ptr, Ptr, I64) -> Ptr or error;
    DICT_POP_OR = "py_dict_pop_or"(Ptr, I64, I64) -> I64;
    DICT_SET_DEFAULT = "py_dict_set_default"(Ptr, I64, I64) -> I64;
    DICT_UPDATE = "py_dict_update"(Ptr, Ptr);
    DICT_CLEAR = "py_dict_clear"(Ptr);
    DICT_LOCK = "py_dict_lock"(Ptr);
    DICT_CHECK_LOCK = "py_dict_check_lock"(Ptr, I64) -> Bool or error;
    DICT_COPY = "py_dict_copy"(Ptr) -> Ptr;
    DICT_KEYS = "py_dict_keys"(Ptr) -> Ptr;
    DICT_VALUES = "py_dict_values"(Ptr) -> Ptr;
    DICT_TO_STR = "py_dict_to_str"(Ptr) -> Ptr or error;
    DICT_PRINT = "py_dict_print"(Ptr) or error;
    // Set items are passed like list items. The numbers after the operands say
    // what to do, see the functions.
    SET_NEW = "py_set_new"(Ptr, I64) -> Ptr;
    SET_RELEASE = "py_set_release"(Ptr);
    SET_ADD = "py_set_add"(Ptr, I64);
    SET_DISCARD = "py_set_discard"(Ptr, I64);
    SET_REMOVE = "py_set_remove"(Ptr, I64, I64) or error;
    SET_POP = "py_set_pop"(Ptr, I64) -> I64 or error;
    SET_CLEAR = "py_set_clear"(Ptr);
    SET_COPY = "py_set_copy"(Ptr) -> Ptr;
    SET_CONTAINS = "py_set_contains"(Ptr, I64) -> Bool;
    SET_NEXT = "py_set_next"(Ptr, I64, I64, I64) -> I64 or error;
    SET_ENTRY = "py_set_entry"(Ptr, I64) -> I64;
    SET_ITEMS = "py_set_items"(Ptr) -> Ptr;
    SET_UPDATE = "py_set_update"(Ptr, Ptr, I64);
    SET_COMBINE = "py_set_combine"(Ptr, Ptr, I64) -> Ptr;
    SET_COMPARE = "py_set_compare"(Ptr, Ptr, I64) -> Bool;
    SET_TO_STR = "py_set_to_str"(Ptr) -> Ptr or error;
    SET_PRINT = "py_set_print"(Ptr) or error;
    // The first argument holds the kinds of the items, see `tuple_kind` in the
    // lowering; the second is their number. The items must be stored at once.
    TUPLE_NEW = "py_tuple_new"(Ptr, I64) -> Ptr;
    TUPLE_RELEASE = "py_tuple_release"(Ptr);
    TUPLE_EQUAL = "py_tuple_equal"(Ptr, Ptr) -> Bool or error;
    TUPLE_COMPARE = "py_tuple_compare"(Ptr, Ptr, I64, I64) -> Bool or error;
    // The number before the line is the kind of the results.
    TUPLE_INDEX = "py_tuple_index"(Ptr, I64, I64, I64) -> I64 or error;
    TUPLE_TO_LIST = "py_tuple_to_list"(Ptr, I64, I64) -> Ptr or error;
    TUPLE_FIND = "py_tuple_find"(Ptr, I64, I64) -> I64 or error;
    LISTS_ROW = "py_lists_row"(Ptr, I64) -> Ptr;
    LIST_TO_TUPLE = "py_list_to_tuple"(Ptr) -> Ptr;
    LIST_SLICE_TO_TUPLE = "py_list_slice_to_tuple"(Ptr, I64, I64) -> Ptr;
    // The number is the kind that all items get.
    TUPLE_CONVERT = "py_tuple_convert"(Ptr, I64, I64) -> Ptr or error;
    TUPLE_SLICE = "py_tuple_slice"(Ptr, I64, I64, I64, I64) -> Ptr or error;
    TUPLE_CONCAT = "py_tuple_concat"(Ptr, Ptr, I64, I64) -> Ptr or error;
    TUPLE_TO_STR = "py_tuple_to_str"(Ptr) -> Ptr or error;
    TUPLE_PRINT = "py_tuple_print"(Ptr) or error;
    // Describe a class: number and name. Then the numbers of all classes it
    // derives from, in order, what is special about it (see the function), the
    // kind of each attribute, and the methods of `HOOKS` with the class
    // that a second operand must have. This happens before anything else runs.
    CLASS_DEFINE = "py_class_define"(I64, Ptr);
    CLASS_BASE = "py_class_base"(I64, I64);
    CLASS_FLAGS = "py_class_flags"(I64, I64);
    CLASS_FIELD = "py_class_field"(I64, I64);
    CLASS_VALUE = "py_class_value"(I64, I64);
    CLASS_HOOK = "py_class_hook"(I64, I64, Ptr, I64);
    // What objects of a class do in containers with what the `__eq__` above does not
    // accept: they are never equal, or they are tuples, whose items are in the attributes
    // that follow. Or there is another function, which perhaps takes a mixed value. Then
    // the kinds that it accepts, each with the number of a class or the kinds of the items.
    CLASS_EQUALITY_NEVER = "py_class_equality_never"(I64);
    CLASS_EQUALITY_TUPLE = "py_class_equality_tuple"(I64);
    CLASS_EQUALITY_FIELD = "py_class_equality_field"(I64, I64);
    CLASS_EQUALITY = "py_class_equality"(I64, Ptr, I64);
    CLASS_EQUALITY_WITH = "py_class_equality_with"(I64, I64, I64);
    // For programs in which freeing an object can run code of the program, see
    // `finalizers.rs`. The first one comes before anything else, and the second one
    // wherever that code can run.
    USE_CHECKPOINTS = "py_use_checkpoints"();
    CHECKPOINT = "py_checkpoint"();
    // Comes before the global variables are released at the end.
    FINISH = "py_finish"(I64);
    // Comes between those two for each global variable: kind and value.
    END_GLOBAL = "py_end_global"(I64, I64);
    // Gives a variable to the pending exception: kind and value.
    KEEP = "py_keep"(I64, I64);
    // Stores an object in an attribute, by position, that does not own it.
    WEAK_SET = "py_weak_set"(Ptr, I64, Ptr);
    // Functions that are used as values are described like classes, with
    // numbers after those of the classes: number, name, how to print it. Their
    // attributes are what they capture.
    FUNCTION_DEFINE = "py_function_define"(I64, Ptr, Ptr);
    // The only value of a function that captures nothing.
    FUNCTION_STATIC = "py_function_static"(I64) -> Ptr;
    FUNCTION_NAME = "py_function_name"(Ptr, I64) -> Ptr or error;
    // Objects can be null, which stands for None, unless noted otherwise.
    OBJECT_NEW = "py_object_new"(I64) -> Ptr;
    OBJECT_RETAIN = "py_object_retain"(Ptr);
    OBJECT_RELEASE = "py_object_release"(Ptr);
    // Whether an attribute has been assigned. The object must not be null.
    OBJECT_HAS = "py_object_has"(Ptr, I64) -> Bool;
    OBJECT_MARK = "py_object_mark"(Ptr, I64);
    OBJECT_ORDER = "py_object_order"(Ptr, I64, I64);
    OBJECT_UNORDER = "py_object_unorder"(Ptr, I64, I64);
    OBJECT_UNMARK = "py_object_unmark"(Ptr, I64, Ptr, I64) or error;
    // The third argument is a `CompareOp`, as above.
    OBJECT_COMPARE = "py_object_compare"(Ptr, Ptr, I64, I64) -> Bool or error;
    OBJECT_TRUTHY = "py_object_truthy"(Ptr, I64) -> Bool or error;
    OBJECT_LEN = "py_object_len"(Ptr, I64) -> I64 or error;
    OBJECT_REPR = "py_object_repr"(Ptr) -> Ptr or error;
    OBJECT_TO_STR = "py_object_to_str"(Ptr) -> Ptr or error;
    OBJECT_PRINT = "py_object_print"(Ptr) or error;
    OBJECT_TYPE_NAME = "py_object_type_name"(Ptr) -> Ptr;
    // The second argument is a rule, see the functions.
    CHECK_ITEMS = "py_check_items"(Ptr, Ptr, I64) or error;
    CHECK_OPTIONS = "py_check_options"(Ptr, Ptr, I64) or error;
    CHECK_BOTH = "py_check_both"(Ptr, Ptr, Ptr, I64) or error;
    // Adds the items of a dict with other keys than those in the string.
    DICT_ADD_REST = "py_dict_add_rest"(Ptr, Ptr, Ptr);
    // Must come first in programs that can catch errors.
    CATCH_ERRORS = "py_catch_errors"();
    // Takes ownership of the tuple of arguments, or null if there are none.
    EXCEPTION_INIT = "py_exception_init"(Ptr, Ptr) or error;
    // Which kinds of arguments from one origin fit the type of `args`.
    EXCEPTION_KINDS = "py_exception_kinds"(I64, I64);
    // The kinds of the items of tuples among them.
    EXCEPTION_TUPLE = "py_exception_tuple"(I64, Ptr);
    // The whole type of their items, if more than the items of tuples must change.
    EXCEPTION_SHAPE = "py_exception_shape"(Ptr);
    // Takes ownership of the second exception, the cause of the first.
    EXCEPTION_CAUSE = "py_exception_cause"(Ptr, Ptr);
    // Around the blocks that handle an exception, for programs that need it.
    HANDLE = "py_handle"(Ptr);
    HANDLED = "py_handled"();
    RAISE_AGAIN = "py_raise_again"(I64);
    // Takes ownership of an exception, which becomes the pending one.
    RAISE = "py_raise"(Ptr, I64);
    // Passes on the pending exception.
    TAKE_RAISED = "py_take_raised"() -> Ptr;
    // The second argument is the number of a class.
    EXCEPTION_MATCHES = "py_exception_matches"(Ptr, I64) -> Bool;
    // The second argument is the number of the class for types.
    EXCEPTION_TYPE = "py_exception_type"(Ptr, I64) -> Ptr;
    // Generators and coroutines: the function that runs the body, how it is
    // printed, the number of places for variables, the kinds of what it yields,
    // is sent and returns, and 0, or 1 for a coroutine, or 2 for an asynchronous generator.
    GENERATOR_NEW = "py_generator_new"(I64, Ptr, I64, I64, I64, I64, I64) -> Ptr;
    GENERATOR_RELEASE = "py_generator_release"(Ptr);
    // These run the body up to the next `yield`, and return whether there was
    // one. If the flag is set, StopIteration is raised otherwise.
    GENERATOR_NEXT = "py_generator_next"(Ptr, Bool, I64) -> Bool or error;
    // Takes ownership of the value.
    GENERATOR_SEND = "py_generator_send"(Ptr, I64, I64) -> Bool or error;
    // Takes ownership of the exception.
    GENERATOR_THROW = "py_generator_throw"(Ptr, Ptr, I64) -> Bool or error;
    GENERATOR_CLOSE = "py_generator_close"(Ptr, I64) or error;
    // What was sent, for the generator itself. The flag says whether nothing
    // is an answer too.
    GENERATOR_SENT = "py_generator_sent"(Ptr, Bool, I64) -> I64 or error;
    GENERATOR_DROP_SENT = "py_generator_drop_sent"(Ptr);
    // The body ends with the pending exception.
    GENERATOR_FAILED = "py_generator_failed"(Ptr);
    // Runs the second generator on behalf of the first one, for `yield from`
    // and `await`. The flag says whether it must have a result.
    GENERATOR_DELEGATE = "py_generator_delegate"(Ptr, Ptr, Bool, I64) -> Bool or error;
    GENERATOR_TYPE_NAME = "py_generator_type_name"(Ptr) -> Ptr;
    // The second argument is the kind of the value.
    VALUE_REPR = "py_value_repr"(Ptr, I64) -> Ptr or error;
    // The coroutine that calls this waits for a task. Returns whether it is not
    // done yet.
    TASK_AWAIT = "py_task_await"(Ptr, Ptr, I64) -> Bool or error;
    TASK_RELEASE = "py_task_release"(Ptr);
    TASK_RESULT = "py_task_result"(Ptr, I64) -> I64 or error;
    ASYNC_RUN = "py_async_run"(Ptr, I64) -> I64 or error;
    ASYNC_START = "py_async_start"(Ptr, I64) -> Ptr or error;
    ASYNC_HIDDEN = "py_async_hidden"(Ptr) -> Ptr;
    // The kind of the result
    ASYNC_FUTURE = "py_async_future"(I64) -> Ptr;
    // The tasks, whether exceptions are results, the kind of the items of a list, and
    // those of a tuple or null.
    ASYNC_GATHER = "py_async_gather"(Ptr, Bool, I64, Ptr, I64) -> Ptr or error;
    // Takes ownership of the result.
    ASYNC_FINISH = "py_async_finish"(Ptr, I64);
    // These run an asynchronous generator until it yields, ends or waits for something.
    // They return 1, 0 or 2. After a 2, `ASYNC_RESUME` goes on.
    ASYNC_NEXT = "py_async_next"(Ptr, I64) -> I64 or error;
    ASYNC_SEND = "py_async_send"(Ptr, I64, I64) -> I64 or error;
    ASYNC_THROW = "py_async_throw"(Ptr, Ptr, I64) -> I64 or error;
    ASYNC_CLOSE = "py_async_close"(Ptr, I64) -> I64 or error;
    ASYNC_RESUME = "py_async_resume"(Ptr, I64) -> I64 or error;
    ASYNC_RESUME_CLOSE = "py_async_resume_close"(Ptr, I64) -> I64 or error;
    // Raises StopAsyncIteration.
    ASYNC_ENDED = "py_async_ended"(I64);
    // The number and the name of an imported file.
    FILE_NAME = "py_file_name"(I64, Ptr);
    // The class of files, and which attribute is the number of the file.
    CLASS_FILE = "py_class_file"(I64, I64);
    // The next line of a file object, or an empty string at the end.
    FILE_NEXT = "py_file_next"(Ptr, I64) -> Ptr or error;
    // Files of the program: the number, the path, and a hash of the text.
    TRACE_FILE = "py_trace_file"(I64, Ptr, I64);
    // The first and last lines and the names of functions.
    PLACES = "py_places"(Ptr);
    // Where the pending exception comes from: the name of the function, and the line.
    TRACE = "py_trace"(Ptr, I64);
    // The line of a call from the program to a library module.
    LIBRARY_CALL = "py_library_call"(I64);
    // These six always fail.
    NOT_CALLABLE = "py_not_callable"(I64) or error;
    NO_ATTRIBUTE = "py_no_attribute"(Ptr, Ptr, I64);
    INDEX_ERROR = "py_index_error"(Bool, I64);
    OVERFLOW = "py_overflow"(I64);
    UNBOUND = "py_unbound"(Ptr, Bool, I64);
    RECURSION = "py_recursion"();
}

/// The types that functions for library modules can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Nothing,
    Int,
    Float,
    Truth,
    Text,
    /// Bytes
    Data,
    /// An integer of any size.
    Big,
    Texts,
    Floats,
    Ints,
    /// Any value that JSON can have, also None.
    Json,
    /// A dict of such values, with texts as keys.
    Members,
    /// A list of values of any type.
    Values,
    /// A dict of any type.
    Entries,
    /// An exception. The result can also be None.
    Error,
    /// An object of a class of the program, or a function. Only for arguments.
    Object,
    /// A task or future with any result. As the result of a function, it has none.
    Task,
}

impl Kind {
    pub fn to_type(self) -> Type {
        match self {
            Kind::Nothing => Type::None,
            Kind::Int => Type::Int,
            Kind::Float => Type::Float,
            Kind::Truth => Type::Bool,
            Kind::Text => Type::Str,
            Kind::Data => Type::Bytes,
            Kind::Big => Type::Big,
            Kind::Texts => Type::Str.list(),
            Kind::Floats => Type::Float.list(),
            Kind::Ints => Type::Int.list(),
            Kind::Json => Type::Json.or_none(),
            Kind::Members => Type::dict(Type::Str, Type::Json.or_none()),
            Kind::Values => Type::Unknown.list(),
            Kind::Entries => Type::dict(Type::Unknown, Type::Unknown),
            Kind::Error | Kind::Object => Type::Unknown,
            Kind::Task => Type::task(Type::None),
        }
    }
}

/// A function that library modules call by its name with `__` in front.
#[derive(Debug)]
pub struct Native {
    pub name: &'static str,
    pub params: &'static [Kind],
    pub ret: Kind,
    pub function: RuntimeFn,
}

macro_rules! natives {
    ($($name:literal ($($param:ident),*) -> $ret:ident;)*) => {
        pub static NATIVES: &[Native] = &[$(Native {
            name: $name,
            params: &[$(Kind::$param),*],
            ret: Kind::$ret,
            function: RuntimeFn {
                name: concat!("py_", $name),
                params: &[$(natives!(@machine $param),)* I64],
                ret: natives!(@ret $ret),
                raises: true,
            },
        }),*];
    };
    (@ret Nothing) => { None };
    (@ret $kind:ident) => { Some(natives!(@machine $kind)) };
    (@machine Int) => { I64 };
    (@machine Float) => { F64 };
    (@machine Truth) => { Bool };
    (@machine $kind:ident) => { Ptr };
}

// Each gets the source line as an extra argument, and can fail. They are in
// `library.rs`.
natives! {
    // The core of asyncio, see `tasks.rs`.
    "async_timer"(Float) -> Task;
    "async_pause"() -> Task;
    // 0 before the end, 1 after it, and 2 if it was cancelled.
    "async_state"(Task) -> Int;
    "async_error"(Task) -> Error;
    // A future whose result is None, and its end.
    "async_waiter"() -> Task;
    "async_wake"(Task) -> Nothing;
    "async_fail"(Task, Error) -> Nothing;
    "async_cancel"(Task, Error) -> Truth;
    // Changes how often it was cancelled, and gives the number.
    "async_cancels"(Task, Int) -> Int;
    "async_current"() -> Task;
    // The tasks that are not done, by number.
    "async_count"() -> Int;
    "async_task"(Int) -> Task;
    "async_same"(Task) -> Task;
    "async_name"(Task) -> Text;
    "async_set_name"(Task, Text) -> Nothing;
    // Runs a hidden task once another one is done, or after some seconds.
    "async_attach"(Task, Task) -> Nothing;
    "async_detach"(Task, Task) -> Truth;
    "async_later"(Float, Task) -> Nothing;
    "async_is_running"() -> Truth;
    "math_acos"(Float) -> Float;
    "math_acosh"(Float) -> Float;
    "math_asin"(Float) -> Float;
    "math_asinh"(Float) -> Float;
    "math_atan"(Float) -> Float;
    "math_atanh"(Float) -> Float;
    "math_cbrt"(Float) -> Float;
    "math_cos"(Float) -> Float;
    "math_cosh"(Float) -> Float;
    "math_exp"(Float) -> Float;
    "math_exp2"(Float) -> Float;
    "math_expm1"(Float) -> Float;
    "math_fabs"(Float) -> Float;
    "math_log"(Float) -> Float;
    "math_log_big"(Big) -> Float;
    "math_log2_big"(Big) -> Float;
    "math_log10_big"(Big) -> Float;
    "math_isqrt_big"(Big) -> Big;
    "sys_most_digits"() -> Int;
    "sys_set_most_digits"(Int) -> Nothing;
    "math_log10"(Float) -> Float;
    "math_log1p"(Float) -> Float;
    "math_log2"(Float) -> Float;
    "math_sin"(Float) -> Float;
    "math_sinh"(Float) -> Float;
    "math_sqrt"(Float) -> Float;
    "math_tan"(Float) -> Float;
    "math_tanh"(Float) -> Float;
    "math_atan2"(Float, Float) -> Float;
    "math_copysign"(Float, Float) -> Float;
    "math_fmod"(Float, Float) -> Float;
    "math_pow"(Float, Float) -> Float;
    "math_norm"(Floats) -> Float;
    "math_fsum"(Floats) -> Float;
    "math_erf"(Float) -> Float;
    "math_erfc"(Float) -> Float;
    "math_gamma"(Float) -> Float;
    "math_lgamma"(Float) -> Float;
    "math_fma"(Float, Float, Float) -> Float;
    "math_remainder"(Float, Float) -> Float;
    "math_mantissa"(Float) -> Float;
    "math_exponent"(Float) -> Int;
    "math_ldexp"(Float, Big) -> Float;
    "math_next"(Float, Float) -> Float;
    "math_next_steps"(Float, Float, Big) -> Float;
    "math_ulp"(Float) -> Float;
    "math_sumprod"(Float, Floats, Floats) -> Float;
    "math_floor"(Float) -> Big;
    "math_ceil"(Float) -> Big;
    "math_trunc"(Float) -> Big;
    "math_isqrt"(Int) -> Int;
    // Where numbers come from, see `Source`, is the first argument.
    "random_new"() -> Data;
    "random_state"(Data) -> Ints;
    "random_set_state"(Data, Ints) -> Nothing;
    "random_seed"(Data, Int) -> Nothing;
    "random_entropy"(Data) -> Nothing;
    "random_random"(Data) -> Float;
    "random_seed_big"(Data, Big) -> Nothing;
    "random_bits"(Data, Int) -> Big;
    "random_below"(Data, Int) -> Int;
    "random_below_big"(Data, Big) -> Big;
    "time_time"() -> Float;
    "time_time_ns"() -> Int;
    "time_counter"() -> Float;
    "time_counter_ns"() -> Int;
    "time_sleep"(Float) -> Nothing;
    "time_zone_offset"(Int) -> Int;
    "date_to_days"(Int, Int, Int) -> Int;
    "date_to_us"(Int, Int, Int, Int, Int, Int, Int) -> Int;
    "date_from_days"(Int) -> Int;
    "datetime_from_us"(Int) -> Int;
    // Adds days, seconds and microseconds to a date and time.
    "datetime_add"(Int, Int, Int, Int, Int, Int, Int, Int, Int, Int) -> Int;
    "is_datetime"(Int, Int, Int, Int, Int, Int, Int) -> Truth;
    "time_from_us"(Int) -> Int;
    "sys_argv"() -> Texts;
    "sys_platform"() -> Text;
    // (path, mode, encoding, what to do with errors, how to treat line ends)
    "file_open"(Text, Text, Text, Text, Int) -> Int;
    // (file, most characters or -1)
    "file_read"(Int, Int) -> Text;
    "file_line"(Int) -> Text;
    // The same for files in binary mode.
    "file_read_data"(Int, Int) -> Data;
    "file_line_data"(Int) -> Data;
    "file_write_data"(Int, Data) -> Int;
    "file_write"(Int, Text) -> Int;
    "file_flush"(Int) -> Nothing;
    "file_close"(Int) -> Nothing;
    "file_closed"(Int) -> Truth;
    "file_share"(Int) -> Int;
    "file_memory"(Data, Int) -> Int;
    "file_contents"(Int) -> Data;
    "file_redirect"(Int, Int) -> Int;
    "file_leave"(Int) -> Nothing;
    "file_seek"(Int, Int, Int, Truth) -> Int;
    "file_truncate"(Int, Int, Truth, Truth) -> Int;
    "file_tell"(Int, Truth) -> Int;
    // Prints to the standard output. (text, whether to flush)
    "file_print"(Text, Truth) -> Nothing;
    // (path, which question)
    "str_ascii"(Text) -> Text;
    "os_is"(Text, Int) -> Truth;
    "os_path"(Text) -> Text;
    "os_real"(Text) -> Text;
    "os_size"(Text) -> Int;
    // (path, what to do)
    "os_change"(Text, Int) -> Nothing;
    "os_rename"(Text, Text, Truth) -> Nothing;
    "error_current"() -> Error;
    // See `finalizers.rs`.
    "gc_collect"() -> Int;
    "gc_enable"(Truth) -> Nothing;
    "gc_is_enabled"() -> Truth;
    "gc_count"() -> Int;
    "weak_count"(Object) -> Int;
    "weak_keep"(Object, Truth) -> Nothing;
    "weak_is_exit"() -> Truth;
    // (exception, whether those that led to it are shown, how many functions)
    "error_lines"(Error, Truth, Int) -> Texts;
    "error_text"(Error) -> Texts;
    "error_trace"(Error) -> Data;
    "error_set_trace"(Error, Data) -> Nothing;
    "trace_parts"(Data) -> Texts;
    "call_line"() -> Int;
    "call_path"() -> Text;
    "call_module"() -> Text;
    "source_line"(Text, Int) -> Text;
    "call_function"() -> Text;
    // See `tools.rs` for these, down to the programs.
    "os_stat"(Text, Truth) -> Ints;
    "os_access"(Text, Int) -> Truth;
    "os_mode"(Text, Int) -> Nothing;
    "os_times"(Text, Int, Int) -> Nothing;
    "os_link"(Text, Text, Int) -> Nothing;
    "os_read_link"(Text) -> Text;
    "os_process"() -> Int;
    "os_processors"() -> Int;
    "os_enter"(Text) -> Nothing;
    "os_end"(Int) -> Nothing;
    "os_executable"() -> Text;
    "os_set_variable"(Text, Text) -> Nothing;
    "os_remove_variable"(Text) -> Nothing;
    "os_variables"() -> Texts;
    "os_random"(Int) -> Data;
    "os_is_terminal"(Int) -> Truth;
    "os_terminal"() -> Int;
    "os_error_text"(Int) -> Text;
    "time_process"() -> Float;
    "time_zone_name"(Truth) -> Text;
    "time_is_summer"(Int) -> Truth;
    // (data, place, size, whether it has a sign, whether the first byte counts most)
    // The sum of two coefficients with their exponents, or the difference, or 0 if that is
    // not simple: if one of them or the result is 0 or has more than 15 digits.
    "decimal_sum"(Big, Int, Big, Int, Truth) -> Int;
    // For struct. The number after the place is the letter, and the size times 256, and
    // 65536 if the first byte is the highest, and 131072 for the formats of C.
    "data_new"(Int) -> Data;
    "data_put"(Data, Int, Data) -> Nothing;
    "data_put_int"(Data, Int, Int, Big) -> Truth;
    "data_put_float"(Data, Int, Int, Float) -> Nothing;
    "data_get_int"(Data, Int, Int) -> Big;
    "data_get_small"(Data, Int, Int) -> Int;
    "data_get_float"(Data, Int, Int) -> Float;
    // (arguments, command for the shell, folder, environment, whether there is one, input, output, errors)
    "process_start"(Texts, Text, Text, Texts, Truth, Int, Int, Int) -> Int;
    "process_number"(Int) -> Int;
    "process_wait"(Int, Float) -> Int;
    "process_signal"(Int, Int) -> Nothing;
    // (program, input, whether there is one, seconds)
    "process_talk"(Int, Data, Truth, Float) -> Truth;
    "process_output"(Int, Int) -> Data;
    "process_file"(Int, Int, Text, Text) -> Int;
    "process_return"(Int, Int, Int) -> Nothing;
    "os_list"(Text) -> Texts;
    "os_folder"() -> Text;
    "os_has_variable"(Text) -> Truth;
    "os_variable"(Text) -> Text;
    // Patterns and templates are numbers. -1 stands for an error.
    "re_compile"(Text, Int) -> Int;
    "count_items"(Entries, Values) -> Truth;
    // Makes the next permutation, for itertools. (the items, what is left to do at each place)
    "permute"(Values, Values) -> Truth;
    // Replaces the only item of a list by its copy. (the list, whether it is a deep copy)
    "copy"(Values, Truth) -> Nothing;
    // (the algorithm, the state so far, whole blocks) gives the next state
    "hash_add"(Int, Data, Data, Int) -> Data;
    // (the algorithm, the state so far, the rest, the number of all bytes)
    "hash_end"(Int, Data, Data, Int) -> Data;
    "json_read"(Text) -> Json;
    // With a mark in front of all texts, see `JsonReader`.
    "json_read_marked"(Text, Truth, Int, Truth) -> Json;
    "json_read_loosely"(Text) -> Json;
    "json_members"(Json) -> Members;
    "json_null"() -> Json;
    "json_problem"() -> Text;
    "json_problem_place"() -> Int;
    "json_begin"() -> Nothing;
    "json_result"() -> Text;
    "json_write"(Values, Text, Text, Text, Truth, Truth, Truth, Truth) -> Truth;
    "json_end"() -> Nothing;
    "json_put"(Text) -> Nothing;
    "json_put_int"(Int) -> Nothing;
    "json_put_int_big"(Big) -> Nothing;
    "json_put_float"(Float) -> Nothing;
    "json_put_quoted"(Text, Truth) -> Nothing;
    "re_template"(Int, Text) -> Int;
    "re_error"() -> Text;
    "re_error_place"() -> Int;
    "re_flags"(Int) -> Int;
    "re_groups"(Int) -> Int;
    // The number of a group or -1, and the other way round.
    "re_group"(Int, Text) -> Int;
    "re_name"(Int, Int) -> Text;
    // (pattern, text, start, end, whether only at the start: 1, or up to the end: 2)
    "re_find"(Int, Text, Int, Int, Int) -> Ints;
    // (pattern, text, start, end, most matches or 0)
    "re_find_all"(Int, Text, Int, Int, Int) -> Ints;
    "re_texts"(Int, Text, Int, Int) -> Texts;
    // (pattern, template, text, most matches or 0)
    "re_replace"(Int, Int, Text, Int) -> Text;
    "re_replaced"() -> Int;
    "re_expand"(Int, Text, Ints) -> Text;
    "re_escape"(Text) -> Text;
    // Objects of CPython as numbers, see `python.rs`. Texts are for error messages.
    "python_wrong"(Int, Text) -> Nothing;
    "python_slot"(Int, Int) -> Int;
    "python_kind"(Int) -> Int;
    "python_true"() -> Int;
    "python_int"(Int, Text) -> Big;
    "python_float"(Int, Text) -> Float;
    "python_text"(Int, Text) -> Text;
    "python_data"(Int, Text) -> Data;
    "python_items"(Int, Int, Text) -> Int;
    "python_len"(Int) -> Int;
    "python_item"(Int, Int) -> Int;
    "python_new_none"() -> Int;
    "python_new_bool"(Truth) -> Int;
    "python_new_int"(Int) -> Int;
    "python_new_int_big"(Big) -> Int;
    "python_new_float"(Float) -> Int;
    "python_new_text"(Text) -> Int;
    "python_new_data"(Data) -> Int;
    "python_new_list"(Int) -> Int;
    "python_new_tuple"(Int) -> Int;
    "python_new_dict"() -> Int;
    "python_new_set"(Int, Truth) -> Int;
    "python_put"(Int, Int, Int) -> Nothing;
    "python_put_pair"(Int, Int, Int) -> Nothing;
}
