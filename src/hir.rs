//! HIR: the program after name resolution and type checking.
//!
//! Every name points at what it means (a local by id, a function by id),
//! every expression has a type, `const` values are already computed, and
//! sugar is gone: `x += 1` is `x = x + 1`, and call and constructor arguments
//! are listed in parameter (or field) order with defaults filled in.

use crate::ast::{BinaryOp, UnaryOp};
use crate::span::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Type {
    Int,
    Float,
    Bool,
    Str,
    /// A value of a `struct`, by its index in `Program::structs`.
    Struct(StructId),
    /// A value of an `enum`, by its index in `Program::enums`.
    Enum(EnumId),
    /// A reference to an object of a `class`, by its index in `Program::structs`
    /// (classes share the table of structs; `StructDef::is_class` tells them apart).
    Class(StructId),
    /// A span of time, held as a number of nanoseconds: `5s`, `100ms`.
    Duration,
    /// `fn(A, B) -> R`: a function as a value, a function or a lambda with the variables it captured. The index is
    /// in `Program::fn_types`; equal types have equal indices.
    Fn(usize),
    /// `Secret[string]`: a credential that cannot be shown, compared or written by accident. It is a counted
    /// string whose buffer is overwritten when the last count goes; `.expose()` is the way out.
    Secret,
    /// A reference to an object of any class that has the methods of the interface,
    /// by its index in `Program::interfaces`. Method calls pick the class at run time.
    Interface(usize),
    /// `?T`: a `T` or `none`. The index is in `Program::optionals`, which holds `T`;
    /// equal types have equal indices.
    Optional(usize),
    /// `!T`: a `T` or an error. The index is in `Program::results`, which holds `T`
    /// (`void` for `!void`).
    Result(usize),
    /// `[]T`: a list of `T`. The index is in `Program::lists`, which holds `T`;
    /// equal types have equal indices.
    List(usize),
    /// `map[K, V]`. The index is in `Program::maps`, which holds `(K, V)`.
    Map(usize),
    /// `set[T]`. The index is in `Program::sets`, which holds `T`.
    Set(usize),
    /// A C scalar type (`c_int`, `c_char`, ...): a number that crosses to C as it is, with no arithmetic of its
    /// own; `int(x)` and `c_int(n)` convert. Never `Void`.
    C(CType),
    /// `*c_char`, `*c_int`, `*c_void`: a pointer to a C type, as C gives it and takes it back.
    CPtr(CType),
    /// `*Point`: a pointer to an `extern "c" struct`, as C gives it and takes it back.
    CStructPtr(StructId),
    /// The type of the literal `{}` until it meets a `map` or `set` that gives it a type.
    EmptyMap,
    /// The built-in `Error` type, made by `error("message")`.
    Failure,
    /// The type of the literal `[]` until it meets a `[]T` that gives it a type.
    EmptyList,
    /// The type of the literal `none` until it meets a `?T` that gives it a type.
    NoneLit,
    #[default]
    Void,
    /// The type of code that never finishes normally: a `return`, a `break`, a
    /// `loop` that is never broken, or an `if` whose branches all do that. It
    /// fits any branch type, so `if x { return 0 } else { 5 }` is an `int`.
    Never,
    /// The type of an expression that already produced an error; it matches
    /// anything, so one mistake is reported once.
    Error,
}

/// The types C has and Harpia names with a `c_` prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CType {
    /// Only behind a pointer: `*c_void`.
    Void,
    Char,
    Int,
    UInt,
    Long,
    ULong,
    /// `size_t`.
    Size,
    Float,
    Double,
}

impl Function {
    /// A C function the program calls: declared here, defined elsewhere.
    pub fn is_import(&self) -> bool {
        self.c_name.is_some() && !self.export
    }
}

impl CType {
    pub const ALL: [CType; 9] = [
        CType::Void,
        CType::Char,
        CType::Int,
        CType::UInt,
        CType::Long,
        CType::ULong,
        CType::Size,
        CType::Float,
        CType::Double,
    ];

    /// The name in harpia.
    pub fn name(self) -> &'static str {
        match self {
            CType::Void => "c_void",
            CType::Char => "c_char",
            CType::Int => "c_int",
            CType::UInt => "c_uint",
            CType::Long => "c_long",
            CType::ULong => "c_ulong",
            CType::Size => "c_size",
            CType::Float => "c_float",
            CType::Double => "c_double",
        }
    }

    /// The type in C.
    pub fn c_name(self) -> &'static str {
        match self {
            CType::Void => "void",
            CType::Char => "char",
            CType::Int => "int",
            CType::UInt => "unsigned int",
            CType::Long => "long",
            CType::ULong => "unsigned long",
            CType::Size => "size_t",
            CType::Float => "float",
            CType::Double => "double",
        }
    }

    pub fn from_name(name: &str) -> Option<CType> {
        CType::ALL.into_iter().find(|c| c.name() == name)
    }

    pub fn is_floating(self) -> bool {
        matches!(self, CType::Float | CType::Double)
    }
}

/// The parameters and the result of a function type, `fn(int, string) -> bool`.
#[derive(Debug, Clone, PartialEq)]
pub struct FnType {
    pub params: Vec<Type>,
    pub ret: Type,
}

/// The tables that name the types made of other types.
pub struct TypeNames<'a> {
    pub fns: &'a [FnType],
    pub structs: &'a [StructDef],
    pub enums: &'a [EnumDef],
    pub optionals: &'a [Type],
    pub results: &'a [Type],
    pub lists: &'a [Type],
    pub maps: &'a [(Type, Type)],
    pub sets: &'a [Type],
    pub interfaces: &'a [String],
}

impl Type {
    /// Classes and interfaces are references to objects.
    pub fn is_reference(self) -> bool {
        matches!(self, Type::Class(_) | Type::Interface(_))
    }

    /// The name the programmer writes.
    pub fn name(self, names: &TypeNames) -> String {
        let (structs, enums) = (names.structs, names.enums);
        match self {
            Type::Fn(id) => {
                let sig = &names.fns[id];
                let params: Vec<String> = sig.params.iter().map(|p| p.name(names)).collect();
                return match sig.ret {
                    Type::Void => format!("fn({})", params.join(", ")),
                    ret => format!("fn({}) -> {}", params.join(", "), ret.name(names)),
                };
            }
            Type::Optional(id) => return format!("?{}", names.optionals[id].name(names)),
            Type::Result(id) => return format!("!{}", names.results[id].name(names)),
            Type::List(id) => return format!("[]{}", names.lists[id].name(names)),
            Type::EmptyList => "[]",
            Type::Map(id) => {
                let (key, value) = names.maps[id];
                return format!("map[{}, {}]", key.name(names), value.name(names));
            }
            Type::Set(id) => return format!("set[{}]", names.sets[id].name(names)),
            Type::EmptyMap => "{}",
            Type::Failure => "Error",
            Type::NoneLit => "none",
            Type::Int => "int",
            Type::Float => "float",
            Type::Bool => "bool",
            Type::Str => "string",
            Type::Duration => "Duration",
            Type::Secret => "Secret[string]",
            Type::C(c) => c.name(),
            Type::CPtr(c) => return format!("*{}", c.name()),
            Type::CStructPtr(id) => return format!("*{}", structs[id].name),
            Type::Struct(id) | Type::Class(id) => return structs[id].name.clone(),
            Type::Enum(id) => return enums[id].name.clone(),
            Type::Interface(id) => return names.interfaces[id].clone(),
            Type::Void => "void",
            Type::Never => "never",
            Type::Error => "{error}",
        }
        .to_string()
    }

    /// Types that `print` and string interpolation can show. A struct shows
    /// as `Point(x: 1, y: 2)`, an enum as its variant: `Circle(radius: 1.5)`.
    pub fn is_printable(self) -> bool {
        matches!(
            self,
            Type::Int
                | Type::Float
                | Type::Bool
                | Type::Str
                | Type::Duration
                | Type::Struct(_)
                | Type::Class(_)
                | Type::Interface(_)
                | Type::Enum(_)
                | Type::Optional(_)
                | Type::Result(_)
                | Type::List(_)
                | Type::Map(_)
                | Type::Set(_)
                | Type::Failure
                | Type::Error
        )
    }

    /// Types with values a variable can hold.
    pub fn has_value(self) -> bool {
        matches!(
            self,
            Type::C(_)
                | Type::CPtr(_)
                | Type::CStructPtr(_)
                | Type::Int
                | Type::Float
                | Type::Bool
                | Type::Str
                | Type::Secret
                | Type::Fn(_)
                | Type::Duration
                | Type::Struct(_)
                | Type::Class(_)
                | Type::Interface(_)
                | Type::Enum(_)
                | Type::Optional(_)
                | Type::Result(_)
                | Type::List(_)
                | Type::Map(_)
                | Type::Set(_)
                | Type::Failure
        )
    }
}

pub type LocalId = usize;
pub type FuncId = usize;
pub type StructId = usize;
pub type EnumId = usize;

#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    /// Every struct comes after the structs its fields hold, so C can define them in order.
    pub structs: Vec<StructDef>,
    /// Enums are separate from structs; C orders both by what they hold.
    pub enums: Vec<EnumDef>,
    /// The `T` of every `?T` the program uses.
    pub optionals: Vec<Type>,
    /// The `T` of every `[]T` the program uses.
    pub lists: Vec<Type>,
    /// The `(K, V)` of every `map[K, V]` the program uses.
    pub maps: Vec<(Type, Type)>,
    /// The `T` of every `set[T]` the program uses.
    pub sets: Vec<Type>,
    /// The `T` of every `!T` the program uses.
    pub results: Vec<Type>,
    /// The parameters and result of every `fn(...) -> R` the program uses.
    pub fn_types: Vec<FnType>,
    /// The name of every interface.
    pub interfaces: Vec<String>,
    pub functions: Vec<Function>,
    /// The lambdas given to C functions as callbacks: each gets a C function with the signature C expects.
    pub callbacks: Vec<FuncId>,
    /// `None` only when the program is checked for its tests, which need no `main`.
    pub main: Option<FuncId>,
    /// The `@test` functions, in source order.
    pub tests: Vec<Test>,
}

/// A function marked `@test`: no parameters, returns nothing or `!void`.
#[derive(Debug, Clone, PartialEq)]
pub struct Test {
    pub name: String,
    pub func: FuncId,
}

/// The tables a type's id points into, for `holds_reference`.
pub struct TypeTables<'a> {
    pub structs: &'a [StructDef],
    pub enums: &'a [EnumDef],
    pub optionals: &'a [Type],
    pub results: &'a [Type],
    pub lists: &'a [Type],
    pub maps: &'a [(Type, Type)],
}

/// Whether a value of `ty` holds a counted reference to an object: a class or
/// interface, or a struct, enum, optional, result, list or map with one inside.
pub fn holds_reference(tables: &TypeTables, ty: Type) -> bool {
    fn walk(t: &TypeTables, ty: Type, seen: &mut Vec<Type>) -> bool {
        if ty.is_reference() {
            return true;
        }
        // `struct Tree { kids: []Tree }` holds a reference only if something else in it does.
        if seen.contains(&ty) {
            return false;
        }
        seen.push(ty);
        match ty {
            Type::Struct(id) => t.structs[id]
                .fields
                .iter()
                .any(|f| !f.weak && walk(t, f.ty, seen)),
            Type::Enum(id) => t.enums[id]
                .variants
                .iter()
                .flat_map(|v| &v.fields)
                .any(|f| walk(t, f.ty, seen)),
            Type::Optional(id) => walk(t, t.optionals[id], seen),
            Type::Result(id) => walk(t, t.results[id], seen),
            Type::List(id) => walk(t, t.lists[id], seen),
            Type::Map(id) => walk(t, t.maps[id].1, seen),
            _ => false,
        }
    }
    walk(tables, ty, &mut Vec::new())
}

impl Program {
    pub fn names(&self) -> TypeNames<'_> {
        TypeNames {
            fns: &self.fn_types,
            structs: &self.structs,
            enums: &self.enums,
            optionals: &self.optionals,
            results: &self.results,
            lists: &self.lists,
            maps: &self.maps,
            sets: &self.sets,
            interfaces: &self.interfaces,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Local {
    pub name: String,
    pub ty: Type,
    pub mutable: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<FieldDef>,
    /// A `class`: values are references to objects that are counted and freed.
    pub is_class: bool,
    /// A tuple `(A, B)`: a struct with no name to write, whose fields are `_0`, `_1`, ... Shown as `(1, "a")`.
    pub is_tuple: bool,
    /// An `extern "c" struct`: it has the layout of a struct C defines, and only C types as fields.
    pub is_c: bool,
    /// The `init` of a class, if it has one; it is a method.
    pub init: Option<FuncId>,
    /// The `deinit` of a class, if it has one; it is a method.
    pub deinit: Option<FuncId>,
    /// The default value of each field (a constant), in field order.
    pub defaults: Vec<Option<Expr>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldDef {
    pub name: String,
    pub ty: Type,
    /// A `weak` field of a class: it does not keep its object alive.
    pub weak: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<VariantDef>,
}

/// A variant and the fields it carries (none for `Red`).
#[derive(Debug, Clone, PartialEq)]
pub struct VariantDef {
    pub name: String,
    pub fields: Vec<FieldDef>,
}

/// The `self` of a method.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Receiver {
    /// The struct or enum the method belongs to.
    pub owner: Type,
    /// `mut fn`: the method changes the value it is called on.
    pub mutable: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Function {
    pub name: String,
    /// `Some` for a method; `self` is then local 0, before the parameters.
    pub receiver: Option<Receiver>,
    /// The first locals after `self`; `params[i]` is the id of the i-th parameter.
    pub params: Vec<LocalId>,
    pub ret: Type,
    pub locals: Vec<Local>,
    pub body: Block,
    /// For a method of an interface: it has no body, it calls the method of
    /// whichever class the object is. Each entry is a class and its method.
    pub dispatch: Option<Vec<(StructId, FuncId)>>,
    /// Whether the body uses `recur`: the emitter then owns the parameters.
    pub uses_recur: bool,
    /// For `extern "c" fn`: the name C knows it by. Without `export` it declares a C function the program calls,
    /// has no body, and calls go through a wrapper; with `export` it is a function of the program that C calls.
    pub c_name: Option<String>,
    /// An `extern "c" fn` with a body: C can call it, by `c_name`.
    pub export: bool,
    /// For a lambda: the locals the function reads from the environment of its closure when it starts, in the order
    /// the closure stores them. Such a function takes the environment as a first, hidden parameter.
    pub captured: Option<Vec<LocalId>>,
}

/// Statements in their own scope, and the value of the block when it is used
/// as one (`if a > b { a } else { b }`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub value: Option<Box<Expr>>,
}

impl Block {
    /// `never` when a statement of the block never finishes, else the type of its value.
    pub fn ty(&self) -> Type {
        if self.stmts.iter().any(Stmt::diverges) {
            Type::Never
        } else {
            self.value.as_ref().map_or(Type::Void, |v| v.ty)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Let {
        local: LocalId,
        value: Expr,
    },
    Assign {
        place: Place,
        value: Expr,
    },
    Expr(Expr),
    Return(Option<Expr>),
    While {
        cond: Expr,
        body: Block,
    },
    /// `for i in start..end`, or `..=` when `inclusive`. `var` is `None` for `for _ in`.
    For {
        var: Option<LocalId>,
        start: Expr,
        end: Expr,
        inclusive: bool,
        body: Block,
    },
    /// `for x in list` and `for i, x in list`: walks the list as it was when the loop began.
    ForEach {
        index: Option<LocalId>,
        var: Option<LocalId>,
        list: Expr,
        body: Block,
    },
    /// Leaves the innermost loop; a `loop` used as a value gets the value.
    Break(Option<Expr>),
    Continue,
    /// Runs when the enclosing block ends, however it ends: last `defer` first.
    Defer(Block),
}

impl Stmt {
    /// Whether the code after this statement never runs.
    pub fn diverges(&self) -> bool {
        match self {
            Stmt::Return(_) | Stmt::Break(_) | Stmt::Continue => true,
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } | Stmt::Expr(value) => {
                value.ty == Type::Never
            }
            Stmt::While { .. } | Stmt::For { .. } | Stmt::ForEach { .. } | Stmt::Defer(_) => false,
        }
    }
}

/// Something that can be assigned to: a local, or a field of one, `a.b.c`.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub local: LocalId,
    /// What is taken from the variable, outermost first.
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Field(usize),
    /// `xs[i]`
    Index(Expr),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub ty: Type,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Local(LocalId),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    /// The operand types decide what the operator does (`+` on strings joins them).
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// `args` are in parameter order; `order` lists their indices in the
    /// order the source wrote them, which is the order they are evaluated in.
    Call {
        func: FuncId,
        args: Vec<Expr>,
        order: Vec<usize>,
    },
    /// `x => x + 1`: makes a closure of the lambda `func` (a function of the program that takes the environment
    /// first), with a copy of each captured value, evaluated now, in the order `Function::captured` lists them.
    Lambda {
        func: FuncId,
        captures: Vec<Expr>,
    },
    /// A lambda given to a C function as a callback: the C function pointer of the lambda `func`, which captured
    /// nothing and whose parameters and result are C types.
    CCallback {
        func: FuncId,
    },
    /// `f(a, b)` where `f` is a value of a function type: the arguments are in parameter order, as written.
    CallValue {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    /// `recv.method(args)`. A `mut fn` gets `recv` as a place, which it changes.
    MethodCall {
        func: FuncId,
        receiver: Box<Expr>,
        args: Vec<Expr>,
        order: Vec<usize>,
    },
    /// `Point(x: 1, y: 2)`: `args` in field order, `order` as for `Call`.
    Construct {
        id: StructId,
        args: Vec<Expr>,
        order: Vec<usize>,
    },
    /// `Shape.Circle(radius: 1.0)`: `args` in field order, `order` as for `Call`.
    Variant {
        id: EnumId,
        variant: usize,
        args: Vec<Expr>,
        order: Vec<usize>,
    },
    /// The first arm whose pattern fits (and whose guard holds) runs. The
    /// checker made sure one always does.
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<Arm>,
    },
    /// An object of a class made into a value of an interface type it implements.
    ToInterface(Box<Expr>),
    /// `none`, typed `?T` once it met its `?T`.
    None,
    /// A `T` made into a `?T`.
    Some(Box<Expr>),
    /// A `T` made into a `!T`; `None` is the success of a `!void`.
    Ok(Option<Box<Expr>>),
    /// An `Error` made into a `!T`.
    Fail(Box<Expr>),
    /// `value?`: the `T` of a `?T` or `!T`, or the function returns `none` or
    /// the error right away.
    Try(Box<Expr>),
    /// `a ?? b`: `a` unless it is `none`; `b` runs only then.
    Coalesce {
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    /// `[a, b, c]`; empty for `[]`.
    List(Vec<Expr>),
    /// `{key: value, ...}`; empty for `{}`, which is also the empty `set`.
    Map(Vec<(Expr, Expr)>),
    /// `list[index]` stops the program when the index is out of range; `map[key]`
    /// when the key is missing.
    Index {
        list: Box<Expr>,
        index: Box<Expr>,
    },
    /// `list[start:end]`: a new list.
    Slice {
        list: Box<Expr>,
        start: Option<Box<Expr>>,
        end: Option<Box<Expr>>,
    },
    /// `value.field`, by field index.
    Field {
        expr: Box<Expr>,
        field: usize,
    },
    Builtin(Builtin),
    /// `recur(args)`: starts the current function again with these arguments, in
    /// parameter order (`order` as for `Call`). Only in tail position; never finishes.
    Recur {
        args: Vec<Expr>,
        order: Vec<usize>,
    },
    /// `else_branch` is another `If` (for `else if`) or a `Block`.
    If {
        cond: Box<Expr>,
        then_block: Block,
        else_branch: Option<Box<Expr>>,
    },
    Block(Block),
    /// Repeats until a `break`; its type is the type of the `break` values.
    Loop(Block),
    /// An expression that already produced an error.
    Error,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    pub pattern: Pat,
    pub guard: Option<Expr>,
    pub body: Expr,
}

/// A checked pattern. Its type is the type of what it is matched against.
#[derive(Debug, Clone, PartialEq)]
pub enum Pat {
    Wild,
    /// A name that takes the value.
    Bind(LocalId),
    Int(i64),
    Bool(bool),
    Str(String),
    Range {
        start: i64,
        end: i64,
        inclusive: bool,
    },
    /// `Circle(r)`: the variant's index and a pattern for each of its fields.
    Variant {
        variant: usize,
        fields: Vec<Pat>,
    },
    /// `(a, b)` on a tuple: a pattern for each element.
    Tuple(Vec<Pat>),
    /// `Some(p)` on a `?T`.
    Some(Box<Pat>),
    /// `none` on a `?T`.
    None,
    /// `Ok(p)` on a `!T`; `Ok` alone for `!void`.
    Ok(Option<Box<Pat>>),
    /// `Err(p)` on a `!T`: `p` matches the `Error`.
    Err(Box<Pat>),
    /// `1 | 2 | 3`; the alternatives bind no names.
    Or(Vec<Pat>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Builtin {
    Print {
        args: Vec<Expr>,
        sep: Box<Expr>,
        end: Box<Expr>,
    },
    Input {
        prompt: Box<Expr>,
    },
    ToString(Box<Expr>),
    ToInt(Box<Expr>),
    ToFloat(Box<Expr>),
    /// `c_int(n)`, `c_double(x)`, ...: an `int` or `float` made into the C type of the expression.
    ToC(CType, Box<Expr>),
    /// A `string` lent to C as a `*c_char`: a copy with a NUL at its end, which lives until the statement ends.
    LendC(Box<Expr>),
    /// `c_string(p)`: the text a `*c_char` points to, copied into a `string`.
    FromC(Box<Expr>),
    /// `is_null(p)`.
    IsNull(Box<Expr>),
    /// `s.expose()`: the `string` inside a `Secret[string]`. The one way out.
    Expose(Box<Expr>),
    /// `c_new_string(s)`: a `*c_char` with a copy of the text, made with `malloc`: C frees it.
    NewCString(Box<Expr>),
    /// `c_free(p)`: gives a pointer back to the C allocator.
    CFree(Box<Expr>),
    /// `p.read()`: the C value a pointer points to.
    PtrRead(Box<Expr>),
    /// `p.write(v)`: stores a C value where a pointer points.
    PtrWrite {
        ptr: Box<Expr>,
        value: Box<Expr>,
    },
    /// `p.offset(n)`: the pointer `n` elements further (or back, when negative).
    PtrOffset {
        ptr: Box<Expr>,
        count: Box<Expr>,
    },
    /// `p.cast_int()`, ...: the same address as a pointer to another C type; also what gives a `*c_int` to a `*c_void`.
    PtrCast(CType, Box<Expr>),
    /// The same address as a pointer to an `extern "c" struct`.
    PtrCastStruct(StructId, Box<Expr>),
    /// `p.elem_size()`: the size in bytes of what the pointer (of this type) points to.
    PtrElemSize(CType, Box<Expr>),
    /// `"a {b} c"`: the parts joined, each converted to a string.
    Interpolate(Vec<Expr>),
    /// `error("message")`
    Error(Box<Expr>),
    /// `e.message` of an `Error`.
    ErrorMessage(Box<Expr>),
    /// A method of `string` (and `join` of a `[]string`), run by the runtime function
    /// `hp_str_<op>`: `recv` first, then `args`.
    StrOp {
        op: &'static str,
        recv: Box<Expr>,
        args: Vec<Expr>,
    },
    /// A function of the standard library, run by the runtime function `hp_<name>`.
    Std {
        name: &'static str,
        args: Vec<Expr>,
    },
    /// `.len` of a list, string, map or set.
    Len(Box<Expr>),
    /// `map.get(key)`: the value, or `none`.
    MapGet {
        map: Box<Expr>,
        key: Box<Expr>,
    },
    /// `map.has(key)`, `set.has(value)`.
    Has {
        coll: Box<Expr>,
        key: Box<Expr>,
    },
    /// `map.remove(key)`, `set.remove(value)`: whether it was there; `coll` is a place.
    Remove {
        coll: Box<Expr>,
        key: Box<Expr>,
    },
    /// `set.add(value)`; `set` is a place.
    SetAdd {
        set: Box<Expr>,
        value: Box<Expr>,
    },
    /// `list.push(value)`; `list` is a place.
    Push {
        list: Box<Expr>,
        value: Box<Expr>,
    },
    /// `list.pop()`: the last element, or `none` when empty; `list` is a place.
    Pop(Box<Expr>),
    /// `clear()` of a list, map or set; it is a place.
    Clear(Box<Expr>),
    /// What `assert` and `assert_eq` run when the check fails: prints the message
    /// (a `string`) and stops the program. Never finishes.
    AssertFailed(Box<Expr>),
}
