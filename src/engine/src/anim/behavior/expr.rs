//! The expression language of `hkbExpressionCondition` and `hkbEvaluateExpressionModifier`:
//! scalar arithmetic, comparisons, `!`, `&&`, `||`, parentheses, variable and event references, and
//! one optional leading assignment. Anything else is a parse error; nothing is guessed.

use super::format::VariableType;
use super::names::{EventId, ValueSlot, VariableStore};

/// What an identifier in an expression names.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Identifier {
    Value(ValueSlot, VariableType),
    /// True while the event is among the events delivered this tick.
    Event(EventId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Number(f32),
    Value(ValueSlot),
    Event(EventId),
    Not(Box<Expr>),
    Negate(Box<Expr>),
    Binary(BinaryOp, Box<Expr>, Box<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AssignTarget {
    Value(ValueSlot),
    Event(EventId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Statement {
    pub target: Option<AssignTarget>,
    pub value: Expr,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ExprErrorKind {
    #[error("unexpected character {0:?}")]
    UnexpectedChar(char),
    #[error("unexpected end of expression")]
    UnexpectedEnd,
    #[error("unexpected {0:?}")]
    UnexpectedToken(String),
    #[error("invalid number {0:?}")]
    InvalidNumber(String),
    #[error("unknown name {0:?}")]
    UnknownName(String),
    #[error("{0:?} is not a scalar variable")]
    NonScalar(String),
    #[error("an assignment is not allowed here")]
    AssignmentNotAllowed,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{kind} at offset {offset}")]
pub struct ExprError {
    pub offset: usize,
    pub kind: ExprErrorKind,
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f32),
    Ident(String),
    Op(&'static str),
}

/// Longest operators first, so `<=` is not read as `<` followed by `=`.
const OPERATORS: [&str; 16] = [
    "==", "!=", "<=", ">=", "&&", "||", "<", ">", "!", "+", "-", "*", "/", "(", ")", "=",
];

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.'
}

fn tokenize(text: &str) -> Result<Vec<(usize, Token)>, ExprError> {
    let mut tokens = Vec::new();
    let mut rest = text.char_indices().peekable();
    while let Some(&(offset, c)) = rest.peek() {
        if c.is_whitespace() {
            rest.next();
        } else if c.is_ascii_digit() || c == '.' {
            let end = number_end(text, offset);
            let literal = &text[offset..end];
            let value = literal.parse::<f32>().map_err(|_| ExprError {
                offset,
                kind: ExprErrorKind::InvalidNumber(literal.to_owned()),
            })?;
            tokens.push((offset, Token::Number(value)));
            while rest.peek().is_some_and(|&(i, _)| i < end) {
                rest.next();
            }
        } else if is_ident_start(c) {
            let end = text[offset..]
                .char_indices()
                .find(|&(_, c)| !is_ident_continue(c))
                .map_or(text.len(), |(i, _)| offset + i);
            tokens.push((offset, Token::Ident(text[offset..end].to_owned())));
            while rest.peek().is_some_and(|&(i, _)| i < end) {
                rest.next();
            }
        } else {
            let op = OPERATORS
                .iter()
                .find(|op| text[offset..].starts_with(**op))
                .ok_or(ExprError {
                    offset,
                    kind: ExprErrorKind::UnexpectedChar(c),
                })?;
            tokens.push((offset, Token::Op(op)));
            for _ in 0..op.len() {
                rest.next();
            }
        }
    }
    Ok(tokens)
}

/// End of a decimal literal with optional fraction and exponent starting at `start`.
fn number_end(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut end = start;
    let digits = |mut i: usize| {
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    end = digits(end);
    if end < bytes.len() && bytes[end] == b'.' {
        end = digits(end + 1);
    }
    if end < bytes.len() && (bytes[end] == b'e' || bytes[end] == b'E') {
        let mut exponent = end + 1;
        if exponent < bytes.len() && (bytes[exponent] == b'+' || bytes[exponent] == b'-') {
            exponent += 1;
        }
        let exponent_end = digits(exponent);
        if exponent_end > exponent {
            end = exponent_end;
        }
    }
    end
}

struct Parser<'a, R> {
    tokens: Vec<(usize, Token)>,
    position: usize,
    end_offset: usize,
    resolve: &'a mut R,
}

impl<R: FnMut(&str) -> Option<Identifier>> Parser<'_, R> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.position).map(|(_, token)| token)
    }

    fn offset(&self) -> usize {
        self.tokens
            .get(self.position)
            .map_or(self.end_offset, |(offset, _)| *offset)
    }

    fn error(&self, kind: ExprErrorKind) -> ExprError {
        ExprError {
            offset: self.offset(),
            kind,
        }
    }

    fn unexpected(&self) -> ExprError {
        match self.peek() {
            None => self.error(ExprErrorKind::UnexpectedEnd),
            Some(Token::Number(value)) => {
                self.error(ExprErrorKind::UnexpectedToken(value.to_string()))
            }
            Some(Token::Ident(name)) => self.error(ExprErrorKind::UnexpectedToken(name.clone())),
            Some(Token::Op(op)) => self.error(ExprErrorKind::UnexpectedToken((*op).to_owned())),
        }
    }

    fn eat(&mut self, op: &str) -> bool {
        let found = matches!(self.peek(), Some(Token::Op(token)) if *token == op);
        if found {
            self.position += 1;
        }
        found
    }

    fn resolve(&mut self, name: &str) -> Result<Identifier, ExprError> {
        (self.resolve)(name).ok_or_else(|| self.error(ExprErrorKind::UnknownName(name.to_owned())))
    }

    fn statement(&mut self) -> Result<Statement, ExprError> {
        let is_assignment = matches!(self.peek(), Some(Token::Ident(_)))
            && matches!(
                self.tokens.get(self.position + 1),
                Some((_, Token::Op("=")))
            );
        let target = if is_assignment {
            let Some(Token::Ident(name)) = self.peek().cloned() else {
                unreachable!("checked above")
            };
            let target = match self.resolve(&name)? {
                Identifier::Value(slot, ty) if ty.is_scalar() => AssignTarget::Value(slot),
                Identifier::Value(..) => return Err(self.error(ExprErrorKind::NonScalar(name))),
                Identifier::Event(event) => AssignTarget::Event(event),
            };
            self.position += 2;
            Some(target)
        } else {
            None
        };
        let value = self.or()?;
        if self.peek().is_some() {
            return Err(self.unexpected());
        }
        Ok(Statement { target, value })
    }

    fn binary_chain(
        &mut self,
        ops: &[(&str, BinaryOp)],
        next: fn(&mut Self) -> Result<Expr, ExprError>,
    ) -> Result<Expr, ExprError> {
        let mut left = next(self)?;
        'outer: loop {
            for (text, op) in ops {
                if self.eat(text) {
                    let right = next(self)?;
                    left = Expr::Binary(*op, Box::new(left), Box::new(right));
                    continue 'outer;
                }
            }
            return Ok(left);
        }
    }

    fn or(&mut self) -> Result<Expr, ExprError> {
        self.binary_chain(&[("||", BinaryOp::Or)], Self::and)
    }

    fn and(&mut self) -> Result<Expr, ExprError> {
        self.binary_chain(&[("&&", BinaryOp::And)], Self::comparison)
    }

    fn comparison(&mut self) -> Result<Expr, ExprError> {
        const COMPARISONS: [(&str, BinaryOp); 6] = [
            ("==", BinaryOp::Eq),
            ("!=", BinaryOp::Ne),
            ("<=", BinaryOp::Le),
            (">=", BinaryOp::Ge),
            ("<", BinaryOp::Lt),
            (">", BinaryOp::Gt),
        ];
        let left = self.additive()?;
        for (text, op) in COMPARISONS {
            if self.eat(text) {
                let right = self.additive()?;
                return Ok(Expr::Binary(op, Box::new(left), Box::new(right)));
            }
        }
        Ok(left)
    }

    fn additive(&mut self) -> Result<Expr, ExprError> {
        self.binary_chain(
            &[("+", BinaryOp::Add), ("-", BinaryOp::Sub)],
            Self::multiplicative,
        )
    }

    fn multiplicative(&mut self) -> Result<Expr, ExprError> {
        self.binary_chain(&[("*", BinaryOp::Mul), ("/", BinaryOp::Div)], Self::unary)
    }

    fn unary(&mut self) -> Result<Expr, ExprError> {
        if self.eat("!") {
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        if self.eat("-") {
            return Ok(Expr::Negate(Box::new(self.unary()?)));
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, ExprError> {
        match self.peek().cloned() {
            Some(Token::Number(value)) => {
                self.position += 1;
                Ok(Expr::Number(value))
            }
            Some(Token::Ident(name)) => {
                let expr = match name.as_str() {
                    "true" => Expr::Number(1.0),
                    "false" => Expr::Number(0.0),
                    _ => match self.resolve(&name)? {
                        Identifier::Value(slot, ty) if ty.is_scalar() => Expr::Value(slot),
                        Identifier::Value(..) => {
                            return Err(self.error(ExprErrorKind::NonScalar(name)));
                        }
                        Identifier::Event(event) => Expr::Event(event),
                    },
                };
                self.position += 1;
                Ok(expr)
            }
            Some(Token::Op("(")) => {
                self.position += 1;
                let inner = self.or()?;
                if !self.eat(")") {
                    return Err(self.unexpected());
                }
                Ok(inner)
            }
            _ => Err(self.unexpected()),
        }
    }
}

/// Parses `[name =] expression`; `resolve` maps each identifier other than `true`/`false`.
pub fn parse_statement(
    text: &str,
    mut resolve: impl FnMut(&str) -> Option<Identifier>,
) -> Result<Statement, ExprError> {
    let tokens = tokenize(text)?;
    let mut parser = Parser {
        tokens,
        position: 0,
        end_offset: text.len(),
        resolve: &mut resolve,
    };
    parser.statement()
}

/// Parses a condition, which must not assign.
pub fn parse_condition(
    text: &str,
    resolve: impl FnMut(&str) -> Option<Identifier>,
) -> Result<Expr, ExprError> {
    let statement = parse_statement(text, resolve)?;
    if statement.target.is_some() {
        return Err(ExprError {
            offset: 0,
            kind: ExprErrorKind::AssignmentNotAllowed,
        });
    }
    Ok(statement.value)
}

fn truth(value: bool) -> f32 {
    if value { 1.0 } else { 0.0 }
}

impl Expr {
    /// Numeric value; booleans are 0 and 1, and a non-zero value is true.
    pub fn eval(&self, vars: &VariableStore, event_raised: &dyn Fn(EventId) -> bool) -> f32 {
        match self {
            Self::Number(value) => *value,
            Self::Value(slot) => vars.get(*slot).as_scalar().unwrap_or(0.0),
            Self::Event(event) => truth(event_raised(*event)),
            Self::Not(inner) => truth(inner.eval(vars, event_raised) == 0.0),
            Self::Negate(inner) => -inner.eval(vars, event_raised),
            Self::Binary(op, left, right) => {
                let left = left.eval(vars, event_raised);
                match op {
                    BinaryOp::Or => truth(left != 0.0 || right.eval(vars, event_raised) != 0.0),
                    BinaryOp::And => truth(left != 0.0 && right.eval(vars, event_raised) != 0.0),
                    _ => apply_arithmetic(*op, left, right.eval(vars, event_raised)),
                }
            }
        }
    }

    pub fn is_true(&self, vars: &VariableStore, event_raised: &dyn Fn(EventId) -> bool) -> bool {
        self.eval(vars, event_raised) != 0.0
    }
}

#[allow(clippy::float_cmp, reason = "the expression language compares exactly")]
fn apply_arithmetic(op: BinaryOp, left: f32, right: f32) -> f32 {
    match op {
        BinaryOp::Eq => truth(left == right),
        BinaryOp::Ne => truth(left != right),
        BinaryOp::Lt => truth(left < right),
        BinaryOp::Le => truth(left <= right),
        BinaryOp::Gt => truth(left > right),
        BinaryOp::Ge => truth(left >= right),
        BinaryOp::Add => left + right,
        BinaryOp::Sub => left - right,
        BinaryOp::Mul => left * right,
        // A NaN or infinity would poison every variable it is assigned to.
        BinaryOp::Div if right == 0.0 => 0.0,
        BinaryOp::Div => left / right,
        BinaryOp::Or | BinaryOp::And => unreachable!("short-circuit operators are handled by eval"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::behavior::names::{NameTableBuilder, Value, VariableId};

    struct Fixture {
        store: VariableStore,
        speed: VariableId,
        flag: VariableId,
        count: VariableId,
        direction: VariableId,
    }

    fn fixture() -> Fixture {
        let mut builder = NameTableBuilder::default();
        let (speed, _) = builder.declare_variable("Speed", VariableType::Real, Value::Real(2.5));
        let (flag, _) = builder.declare_variable("bFlag", VariableType::Bool, Value::Bool(true));
        let (count, _) = builder.declare_variable("iCount", VariableType::Int32, Value::Int(3));
        let (direction, _) = builder.declare_variable(
            "Direction",
            VariableType::Vector4,
            Value::Vector(glam::Vec4::ZERO),
        );
        let (_, store) = builder.finish();
        Fixture {
            store,
            speed,
            flag,
            count,
            direction,
        }
    }

    const JUMP: EventId = EventId(7);

    fn resolver(fixture: &Fixture) -> impl FnMut(&str) -> Option<Identifier> + '_ {
        move |name| match name {
            "Speed" => Some(Identifier::Value(
                ValueSlot::Variable(fixture.speed),
                VariableType::Real,
            )),
            "bFlag" => Some(Identifier::Value(
                ValueSlot::Variable(fixture.flag),
                VariableType::Bool,
            )),
            "iCount" => Some(Identifier::Value(
                ValueSlot::Variable(fixture.count),
                VariableType::Int32,
            )),
            "Direction" => Some(Identifier::Value(
                ValueSlot::Variable(fixture.direction),
                VariableType::Vector4,
            )),
            "Jump" => Some(Identifier::Event(JUMP)),
            _ => None,
        }
    }

    fn eval(text: &str) -> f32 {
        let fixture = fixture();
        let expr = parse_condition(text, resolver(&fixture)).unwrap();
        expr.eval(&fixture.store, &|event| event == JUMP)
    }

    fn error(text: &str) -> ExprError {
        let fixture = fixture();
        parse_statement(text, resolver(&fixture)).unwrap_err()
    }

    #[test]
    fn arithmetic_follows_precedence_and_parentheses() {
        assert_eq!(eval("1 + 2 * 3"), 7.0);
        assert_eq!(eval("(1 + 2) * 3"), 9.0);
        assert_eq!(eval("10 - 4 - 3"), 3.0);
        assert_eq!(eval("-Speed * 2"), -5.0);
        assert_eq!(eval("1.5e1 / .5"), 30.0);
    }

    #[test]
    fn comparisons_and_logic_yield_zero_or_one() {
        assert_eq!(eval("Speed > 2 && iCount == 3"), 1.0);
        assert_eq!(eval("Speed >= 3 || !bFlag"), 0.0);
        assert_eq!(eval("!(iCount != 3)"), 1.0);
        assert_eq!(eval("Speed <= 2.5 && Speed < 2.6"), 1.0);
        assert_eq!(eval("bFlag"), 1.0);
        assert_eq!(eval("true && !false"), 1.0);
    }

    #[test]
    fn and_binds_tighter_than_or() {
        assert_eq!(eval("1 || 0 && 0"), 1.0);
    }

    #[test]
    fn an_event_reference_is_true_while_the_event_is_delivered() {
        assert_eq!(eval("Jump && bFlag"), 1.0);
        let fixture = fixture();
        let expr = parse_condition("Jump", resolver(&fixture)).unwrap();
        assert!(!expr.is_true(&fixture.store, &|_| false));
    }

    #[test]
    fn division_by_zero_is_zero() {
        assert_eq!(eval("Speed / 0"), 0.0);
    }

    #[test]
    fn a_statement_may_assign_to_a_variable_or_an_event() {
        let fixture = fixture();
        let statement = parse_statement("iCount = iCount + 1", resolver(&fixture)).unwrap();
        assert_eq!(
            statement.target,
            Some(AssignTarget::Value(ValueSlot::Variable(fixture.count)))
        );
        assert_eq!(statement.value.eval(&fixture.store, &|_| false), 4.0);
        let statement = parse_statement("Jump = Speed > 1", resolver(&fixture)).unwrap();
        assert_eq!(statement.target, Some(AssignTarget::Event(JUMP)));
    }

    #[test]
    fn a_condition_must_not_assign() {
        let fixture = fixture();
        let error = parse_condition("iCount = 1", resolver(&fixture)).unwrap_err();
        assert_eq!(error.kind, ExprErrorKind::AssignmentNotAllowed);
    }

    #[test]
    fn invalid_syntax_is_an_error_with_its_offset() {
        assert_eq!(
            error("Speed > 1 &"),
            ExprError {
                offset: 10,
                kind: ExprErrorKind::UnexpectedChar('&')
            }
        );
        assert_eq!(
            error("Speed >"),
            ExprError {
                offset: 7,
                kind: ExprErrorKind::UnexpectedEnd
            }
        );
        assert_eq!(
            error("(Speed > 1"),
            ExprError {
                offset: 10,
                kind: ExprErrorKind::UnexpectedEnd
            }
        );
        assert_eq!(
            error("Speed 1"),
            ExprError {
                offset: 6,
                kind: ExprErrorKind::UnexpectedToken("1".to_owned())
            }
        );
        assert_eq!(
            error("1 < 2 < 3"),
            ExprError {
                offset: 6,
                kind: ExprErrorKind::UnexpectedToken("<".to_owned())
            }
        );
        assert_eq!(error("Speed % 2").kind, ExprErrorKind::UnexpectedChar('%'));
    }

    #[test]
    fn unknown_and_non_scalar_names_are_errors() {
        assert_eq!(
            error("Missing > 1"),
            ExprError {
                offset: 0,
                kind: ExprErrorKind::UnknownName("Missing".to_owned())
            }
        );
        assert_eq!(
            error("Direction > 0").kind,
            ExprErrorKind::NonScalar("Direction".to_owned())
        );
        assert_eq!(
            error("Direction = 1").kind,
            ExprErrorKind::NonScalar("Direction".to_owned())
        );
    }
}
