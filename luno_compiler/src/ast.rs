#![allow(dead_code)]

use runtime::span::Span;

// The entire program
#[derive(Debug)]
pub struct Program {
    pub statements: Vec<Statement>,
}

impl Program {
    pub fn new() -> Self {
        Program {
            statements: Vec::new(),
        }
    }
}

// Statements like declarations, while loops, if statements, most keywords, etc
#[derive(Debug)]
pub enum Statement {
    Expr(Expression),
    Declaration {
        names: Vec<String>,
        initial_values: Vec<Expression>,
        scope: Scope,
    },
    Assignment {
        targets: Vec<Expression>,
        values: Vec<Expression>,
    },
    BlockScope {
        statements: Vec<Statement>,
    },
    WhileLoop {
        condition: Expression,
        body: Box<Statement>,
    },
    ForLoop {
        index: String,
        start: Box<Expression>,
        end: Box<Expression>,
        body: Box<Statement>,
    },
    If {
        condition: Expression,
        then_branch: Box<Statement>,
        else_branch: Option<Box<Statement>>,
    },
    GuestBlock {
        language: String,
        source_code: String,
    },
    Return {
        return_values: Vec<Expression>
    },
    Break,
    Continue,
}

// The scope a variable declaration can have
#[derive(Debug)]
pub enum Scope {
    Local,
    Global,
}

// Expressions like math and assignments
#[derive(Debug)]
pub enum Expression {
    Number(f64),
    Variable(String),
    String(String),
    Bool(bool),
    Nil,
    Array(Vec<Expression>),
    Table(Vec<Expression>),
    Binary {
        left: Box<Expression>,
        operator: String,
        right: Box<Expression>,
        span: Span,
    },
    FunctionDecl {
        name: Option<String>,
        params: Vec<String>,
        body: Box<Statement>,
    },
    Call {
        callee: Box<Expression>,
        arguments: Vec<Expression>,
        span: Span,
    },
    Field {
        object: Box<Expression>,
        index: Box<Expression>,
        computed: bool, // computed = obj.field non-computed = obj[field]
        span: Span,
    },
    Unary {
        operator: String,
        right: Box<Expression>,
        span: Span,
    },

    // this is for foo:bar(), the reason this is seperate from `Call` is because
    // while foo:bar() becoming foo.bar(foo) is correct, foo():bar() becoming foo().bar(foo()) is not
    // this means we cant just copy the lhs into the first argument

    // in the future this could be a flag on `Call` because its "better" and "cleaner" but thats a problem for later
    MethodCall { 
        object: Box<Expression>, 
        method_name: String, 
        arguments: Vec<Expression>,
        span: Span,
    },
}

impl Expression {
    pub fn span(&self) -> Option<Span> {
        match self {
            Expression::Binary { span, .. }
            | Expression::Call { span, .. }
            | Expression::Field { span, .. }
            | Expression::Unary { span, .. }
            | Expression::MethodCall { span, .. } => Some(*span),
            _ => None,
        }
    }
}