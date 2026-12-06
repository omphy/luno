use crate::ast::{self, Expression, Statement};
use crate::token::*;
use std::string::String;
use logos::Logos;
use runtime::span::Span;

// Parser struct
struct Parser<'a> {
    // Peekable iterator so we can look ahead at tokens without consuming them
    lexer: std::iter::Peekable<logos::SpannedIter<'a, Token>>,
    /// Byte offset where the most recently consumed token ended
    prev_end: usize,
    /// Source length, used as the start offset at EOF
    eof: usize,
}

impl<'a> Parser<'a> {
    // region:helpers

    /// Create a new parser
    fn new(source: &'a str) -> Self {
        Self {
            lexer: Token::lexer(source).spanned().peekable(),
            prev_end: 0,
            eof: source.len()
        }
    }

    /// Get the next token without advancing
    fn peek(&mut self) -> Option<&Token> {
        match self.lexer.peek() {
            Some((Ok(token), _)) => Some(token),
            Some((Err(_), _)) => panic!("Lexer error: Encountered an unrecognized token!"),
            None => None,
        }
    }

    /// Get the next token while advancing
    fn advance(&mut self) -> Option<Token> {
        match self.lexer.next() {
            Some((Ok(token), span)) => {
                self.prev_end = span.end;
                Some(token)
            }
            Some((Err(_), _)) => panic!("Lexer error: Encountered an unrecognized token!"),
            None => None,
        }
    }

    /// Byte offset where the next token starts
    fn next_start(&mut self) -> usize {
        match self.lexer.peek() {
            Some((_, span)) => span.start,
            None => self.eof,
        }
    }

    /// Span from `start` to the end of the last consumed token
    fn span_from(&self, start: usize) -> Span {
        Span::new(start, self.prev_end)
    }

    /// Check if the next token was the expected one without advancing
    fn check(&mut self, expected: &Token) -> bool {
        match self.peek() {
            Some(t) => t == expected,
            None => false,
        }
    }

    /// Advance and error if the token was an unexpected token
    fn consume(&mut self, expected: Token) -> Result<Token, String> {
        if self.check(&expected) {
            Ok(self.advance().unwrap())
        } else {
            Err(format!("Expected {:?}, found {:?}", expected, self.peek()))
        }
    }

    // endregion:helpers

    /// The very top level of any file
    fn parse_program(&mut self) -> ast::Program {
        let mut program = ast::Program::new();

        while self.peek().is_some() {
            program.statements.push(self.parse_statement());
        }

        program
    }

    /// Simply consumes an identifier 
    fn consume_identifier(&mut self) -> String {
        match self.advance() {
            Some(Token::Identifier(s)) => s,
            other => panic!("Expected an identifier, found {:?}", other),
        }
    }

    // region:pratt parser

    /// This is how much priority each infix (and post/prefix) has.<br>
    /// For example, in `1 + 2 * 3`, even though `+` comes earlier, `*` has a higher priority and will be nested deeper in the AST.
    fn infix_binding_power(token: &Token) -> Option<(u8, u8)> {
        match token {
            Token::Or => Some((10, 11)),
            Token::And => Some((12, 13)),
            Token::Equal | Token::NotEqual | Token::Less | Token::LessEq | Token::More | Token::MoreEq => Some((20, 21)),
            Token::Concat => Some((26, 25)),
            Token::Plus | Token::Minus => Some((30, 31)),
            Token::Multiply | Token::Divide => Some((40, 41)),
            Token::Exponent => Some((51, 50)),
            Token::ParenthesisOpen => Some((60, 61)),
            Token::SquareBracketOpen => Some((80, 81)), 
            Token::Dot | Token::Colon => Some((80, 81)),
            _ => None,
        }
    }

    /// Wrapper for parse_expression_bp with a min binding power of 0
    fn parse_expression(&mut self) -> Expression {
        self.parse_expression_bp(0)
    }

    /// Pratt parsing algorithm for parsing expressions
    fn parse_expression_bp(&mut self, min_bp: u8) -> Expression {
        let start = self.next_start();
        let mut lhs = match self.advance() {
            // Number
            Some(Token::Number(n)) => Expression::Number(n),
            // Strings
            Some(Token::String(str)) => Expression::String(str),
            
            // Bools
            Some(Token::True) => Expression::Bool(true),
            Some(Token::False) => Expression::Bool(false),

            // Nil
            Some(Token::Nil) => Expression::Nil,

            // Variable
            Some(Token::Identifier(name)) => Expression::Variable(name),

            // Parenthesis
            Some(Token::ParenthesisOpen) => {
                // Parse the inner expression with 0 binding power to consume everything until the closing parenthesis no matter what
                let expr = self.parse_expression_bp(0);
                self
                    .consume(Token::ParenthesisClose)
                    .expect("Expected closing parenthesis");
                expr
            }
            // Inline function declaration (function() end)
            Some(Token::Function) => {
                let mut params = Vec::new();

                self.consume(Token::ParenthesisOpen).expect("Expected '(' after 'function'");
                // Parse all the parameters
                self.parse_parameter(&mut params);
                self.consume(Token::ParenthesisClose).expect("Expected ')' after parameters");

                // Parse code in the function
                let body = self.parse_block();

                Expression::FunctionDecl {
                    name: None,
                    params,
                    body: Box::new(body),
                }
            }
            // Arrays
            Some(Token::SquareBracketOpen) => {
                let mut elements = Vec::new();
                
                // Keep parsing elements until the closing bracket
                if self.peek() != Some(&Token::SquareBracketClose) {
                    loop {
                        elements.push(self.parse_expression());
                        
                        if self.check(&Token::Comma) {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                }
                
                self.consume(Token::SquareBracketClose)
                    .expect("expected closing bracket ']' after array elements");

                Expression::Array(elements)
            }

            Some(Token::CurlyBracketOpen) => {
                let mut elements = Vec::new();
                
                // Keep parsing elements until the closing bracket
                if self.peek() != Some(&Token::CurlyBracketClose) {
                    loop {
                        elements.push(self.parse_expression());
                        
                        if self.check(&Token::Comma) {
                            self.advance();
                        } else {
                            break;
                        }
                    }
                }
                
                self.consume(Token::CurlyBracketClose)
                    .expect("expected closing bracket '}' after table elements");

                Expression::Table(elements)
            }
            // Unary minus (-value)
            Some(Token::Minus) => {
                let rhs = self.parse_expression_bp(45);
                Expression::Unary {
                    operator: "-".to_string(),
                    right: Box::new(rhs),
                    span: self.span_from(start),
                }
            }
            // Length operator (#value)
            Some(Token::Hashtag) => {
                let rhs = self.parse_expression_bp(45);
                Expression::Unary {
                    operator: "#".to_string(),
                    right: Box::new(rhs),
                    span: self.span_from(start),
                }
            }
            // Logical not (not value)
            Some(Token::Not) => {
                let rhs = self.parse_expression_bp(45);
                Expression::Unary {
                    operator: "not".to_string(),
                    right: Box::new(rhs),
                    span: self.span_from(start),
                }
            }
            other => panic!("Expected an expression, found {:?}", other),
        };

        // Pratt parsing loop
        while let Some(token) = self.peek() {
            // Break if this is the end
            let (left_bp, right_bp) = match Self::infix_binding_power(token) {
                Some(bp) => bp,
                None => break,
            };

            // Stop parsing if the next operator has lower precedence than the current minimum binding power
            if left_bp < min_bp {
                break;
            }

            let token = self.advance().unwrap();

            // You get the drift at this point
            match token {
                // Postfixes

                // Function calls
                Token::ParenthesisOpen => {
                    let mut arguments = Vec::new();
                    
                    // Get all the arguments
                    if self.peek() != Some(&Token::ParenthesisClose) {
                        loop {
                            arguments.push(self.parse_expression());
                            
                            if self.check(&Token::Comma) {
                                self.advance();
                            } else {
                                break;
                            }
                        }
                    }
                    
                    self.consume(Token::ParenthesisClose)
                    .expect("Expected closing parenthesis ')' after arguments");
                
                    lhs = Expression::Call { callee: Box::new(lhs), arguments, span: self.span_from(start) };
                }
                
                // Computed field access (obj[expr])
                Token::SquareBracketOpen => {
                    let index = self.parse_expression();
                    
                    self.consume(Token::SquareBracketClose)
                    .expect("Expected closing bracket ']' after accessing field");
                
                    lhs = Expression::Field {
                        object: Box::new(lhs),
                        index: Box::new(index),
                        computed: true,
                        span: self.span_from(start),
                    };
                    
                }
                // Uncomputed field access (obj.field)
                Token::Dot => {
                    let field = self.consume_identifier();
                
                    lhs = Expression::Field {
                        object: Box::new(lhs),
                        index: Box::new(Expression::String(field)),
                        computed: true,
                        span: self.span_from(start),
                    };
                    
                }
                // Method call (obj:method(args))
                Token::Colon => {
                    let method_name = self.consume_identifier();
                    
                    self.consume(Token::ParenthesisOpen)
                        .expect("Expected opening parenthesis '(' for method call");
                    
                    let mut arguments = Vec::new();
                    if self.peek() != Some(&Token::ParenthesisClose) {
                        loop {
                            arguments.push(self.parse_expression());
                            if self.check(&Token::Comma) {
                                self.advance();
                            } else {
                                break;
                            }
                        }
                    }
                    
                    self.consume(Token::ParenthesisClose)
                        .expect("Expected closing parenthesis ')' after method arguments");
                
                    lhs = Expression::MethodCall {
                        object: Box::new(lhs),
                        method_name,
                        arguments,
                        span: self.span_from(start),
                    };
                }
            
            // Infixes

            // Concat
            Token::Concat => {
                let operator = "..".to_string();
                let rhs = self.parse_expression_bp(right_bp);

                lhs = Expression::Binary {
                    left: Box::new(lhs),
                    operator,
                    right: Box::new(rhs),
                    span: self.span_from(start),
                }
            }

            // Math operators
            _ => {
                    let operator = match token {
                        // Numbers
                        Token::Plus => "+".to_string(),
                        Token::Minus => "-".to_string(),
                        Token::Multiply => "*".to_string(),
                        Token::Divide => "/".to_string(),
                        Token::Exponent => "^".to_string(),

                        // Boolean
                        Token::And => "and".to_string(),
                        Token::Or => "or".to_string(),
                        Token::Equal => "==".to_string(),
                        Token::NotEqual => "~=".to_string(),
                        Token::Less => "<".to_string(),
                        Token::LessEq => "<=".to_string(),
                        Token::More => ">".to_string(),
                        Token::MoreEq => ">=".to_string(),

                        _ => unreachable!(),
                    };

                    // Parse deeper into tree
                    let rhs = self.parse_expression_bp(right_bp);

                    lhs = Expression::Binary {
                        left: Box::new(lhs),
                        operator,
                        right: Box::new(rhs),
                        span: self.span_from(start),
                    }
                }
            }
        }

        lhs
    }

    // endregion:pratt parser

    fn parse_parameter(&mut self, params: &mut Vec<String>) {
        if self.peek() == Some(&Token::ParenthesisClose) {
            return; // exit immediately if its just ()
        }

        loop {
            match self.advance() {
                Some(Token::Identifier(name)) => params.push(name),
                Some(token) => panic!("Error parsing parameters! Expected identifier, found: {token:?}"),
                None => panic!("Error parsing parameters! Unexpected end of file")
            };

            if self.check(&Token::Comma) {
                self.advance();
            } else {
                break;
            }
        }
    }

    fn parse_statement(&mut self) -> Statement {
        let token = self.peek();

        match token {
            // Function declaration
            Some(Token::Function) => {
                self.advance(); // consume 'function'
                let start = self.next_start();
                
                // Parse table.field:func()
                let mut target = Expression::Variable(self.consume_identifier());
                let mut is_method = false;

                // nested table fields like table.subtable.func
                while self.check(&Token::Dot) {
                    self.advance();
                    let field = self.consume_identifier();
                    target = Expression::Field {
                        object: Box::new(target),
                        index: Box::new(Expression::String(field)),
                        computed: true,
                        span: self.span_from(start)
                    };
                }

                // method definitions
                if self.check(&Token::Colon) {
                    self.advance();
                    let method = self.consume_identifier();
                    target = Expression::Field {
                        object: Box::new(target),
                        index: Box::new(Expression::String(method)),
                        computed: true,
                        span: self.span_from(start)
                    };
                    is_method = true; // :
                }

                let mut params = Vec::new();
                self.consume(Token::ParenthesisOpen).expect("Expected '(' after function name");
                
                if is_method {
                    // add self as first param
                    params.push("self".to_string());
                }

                self.parse_parameter(&mut params);
                self.consume(Token::ParenthesisClose).expect("Expected ')' after parameters");

                let body = self.parse_block();

                Statement::Assignment {
                    targets: vec![target],
                    values: vec![Expression::FunctionDecl {
                        name: None,
                        params,
                        body: Box::new(body),
                    }],
                }
            }

            // Return
            Some(Token::Return) => {
                self.advance(); // consume return
                
                let mut return_values = Vec::new();
                
                // Check if the return is empty
                let is_end_of_block = match self.peek() {
                    Some(Token::End | Token::Else | Token::ElseIf) | None => true,
                    _ => false,
                };

                // If there are values to return parse them
                if !is_end_of_block {
                    loop {
                        return_values.push(self.parse_expression());
                        
                        if self.check(&Token::Comma) {
                            self.advance(); // consume ,
                        } else {
                            break;
                        }
                    }
                }
                
                Statement::Return {
                    return_values
                }
            }
            // Local variable declaration
            Some(Token::Local) => {
                self.advance();

                // local func
                if self.check(&Token::Function) {
                    self.advance(); // consume 'function'
                    let name = self.consume_identifier();
                    
                    let mut params = Vec::new();
                    self.consume(Token::ParenthesisOpen).expect("Expected '('");
                    self.parse_parameter(&mut params);
                    self.consume(Token::ParenthesisClose).expect("Expected ')'");

                    let body = self.parse_block();

                    Statement::Declaration {
                        names: vec![name.clone()],
                        initial_values: vec![Expression::FunctionDecl {
                            name: Some(name),
                            params,
                            body: Box::new(body),
                        }],
                        scope: ast::Scope::Local,
                    }
                } else {
                    // local var
                    self.parse_declaration(ast::Scope::Local)
                }
            }
            // Global variable declaration
            Some(Token::Global) => {
                self.advance();
                self.parse_declaration(ast::Scope::Global)
            }
            // `do end` block 
            Some(Token::Do) => {
                self.advance();
                self.parse_block()
            }
            // `while ... do ... end` block
            Some(Token::While) => {
                self.advance();
                self.parse_while()
            }
            // `if ... then ... end`
            Some(Token::If) => {
                self.advance();
                self.parse_if()
            }
            // `for ... do ... end`
            Some(Token::For) => {
                self.advance();
                self.parse_for()
            }
            // `break`
            Some(Token::Break) => {
                self.advance();
                Statement::Break
            }
            // `continue`
            Some(Token::Continue) => {
                self.advance();
                Statement::Continue
            }

            // `var = ...` and `func()`
            _ => {
                let mut targets = vec![self.parse_expression()];

                while self.check(&Token::Comma) {
                    self.advance();
                    targets.push(self.parse_expression());
                }

                if self.check(&Token::Assign) {
                    self.advance();
                    let mut values = vec![self.parse_expression()];
                    
                    while self.check(&Token::Comma) {
                        self.advance();
                        values.push(self.parse_expression());
                    }
                    Statement::Assignment { targets, values }
                } else {
                    if targets.len() > 1 {
                        panic!("unexpected ',' multiple expressions are only allowed in assignments");
                    }
                    let expr = targets.pop().unwrap();
                    match expr {
                        Expression::Call { .. } | Expression::MethodCall { .. } => {
                            Statement::Expr(expr)
                        }
                        _ => panic!("expected statement, found expression '{:?}'", expr),
                    }
                }
            }
        }
    }

    // local/global
    fn parse_declaration(&mut self, scope: ast::Scope) -> Statement {
        let mut names = Vec::new();
        loop {
            names.push(self.consume_identifier());
            if self.check(&Token::Comma) {
                self.advance();
            } else {
                break;
            }
        }

        let mut initial_values = Vec::new();
        
        if self.check(&Token::Assign) {
            self.advance(); // Consumes '='
            loop {
                initial_values.push(self.parse_expression());
                if self.check(&Token::Comma) {
                    self.advance();
                } else {
                    break;
                }
            }
        }

        Statement::Declaration {
            names,
            initial_values,
            scope,
        }
    }

    /// Parses statements until `end`, `else`, `elseif` or EOF. Does NOT consume the terminator.
    fn parse_block_body(&mut self) -> Statement {
        let mut statements = Vec::new();

        while let Some(token) = self.peek() {
            if matches!(token, Token::End | Token::Else | Token::ElseIf) {
                break;
            }
            statements.push(self.parse_statement());
        }

        Statement::BlockScope { statements }
    }

    // Block like `do end`, `while do` and `if then`
    fn parse_block(&mut self) -> Statement {
        let body = self.parse_block_body();
        self.consume(Token::End).expect("Expected 'end' to close block");
        body
    }

    // While loops
    fn parse_while(&mut self) -> Statement {
        let condition = self.parse_expression();
        self.consume(Token::Do).expect("Expected 'do' when parsing while loop");
        let body = Box::new(self.parse_block());

        Statement::WhileLoop { condition, body }
    }

    // If statements
    fn parse_if(&mut self) -> Statement {
        let condition = self.parse_expression();
        self.consume(Token::Then).expect("Expected 'then' after condition");
        let then_branch = Box::new(self.parse_block_body());

        let else_branch = match self.peek() {
            Some(Token::Else) => {
                self.advance();
                Some(Box::new(self.parse_block())) // consumes the `end`
            }
            Some(Token::ElseIf) => {
                self.advance();
                Some(Box::new(self.parse_if())) // the inner if consumes the shared `end`
            }
            _ => {
                self.consume(Token::End).expect("Expected 'end' to close if");
                None
            }
        };

        Statement::If { condition, then_branch, else_branch }
    }

    // deal with the _ = later
    fn parse_for(&mut self) -> Statement {
        let index = self.consume_identifier();
        let _ = self.consume(Token::Assign);
        let start = Box::new(self.parse_expression());
        let _ = self.consume(Token::Comma);
        let end = Box::new(self.parse_expression());

        let _ = self.consume(Token::Do);
        let body = Box::new(self.parse_block());

        Statement::ForLoop { index, start, end, body }
    }
}

pub fn parse_code(code: &str) -> ast::Program {
    // Temporarily do this before I add an actual error reporter
    let mut debug_lex = Token::lexer(code);
    while let Some(token) = debug_lex.next() {
        if token.is_err() {
            let span = debug_lex.span();

            // Grab a snippet of the code around the error so we can see the context
            let context_start = span.start.saturating_sub(15);
            let context_end = usize::min(code.len(), span.end.saturating_add(15));

            panic!(
                "Unrecognized character: '{}'\nAt index: {}\nContext: {:?}\n-----------------------\n",
                debug_lex.slice(),
                span.start,
                &code[context_start..context_end]
            );
        }
    }

    // Actually parse
    Parser::new(code).parse_program()
}
