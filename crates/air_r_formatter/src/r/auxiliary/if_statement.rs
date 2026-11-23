use crate::prelude::*;
use crate::r::auxiliary::else_clause::FormatRElseClauseOptions;
use air_r_syntax::AnyRExpression;
use air_r_syntax::AnyRStatement;
use air_r_syntax::RExpressionStatement;
use air_r_syntax::RIfStatement;
use air_r_syntax::RIfStatementFields;
use air_r_syntax::RRoot;
use air_r_syntax::RStatementList;
use air_r_syntax::RSyntaxNode;
use biome_formatter::FormatRuleWithOptions;
use biome_formatter::format_args;
use biome_formatter::write;
use biome_rowan::SyntaxResult;

#[derive(Debug, Clone, Default)]
pub(crate) struct FormatRIfStatement {
    pub(crate) braced_statements: Option<BracedStatements>,
}

#[derive(Debug)]
pub(crate) struct FormatRIfStatementOptions {
    pub(crate) braced_statements: Option<BracedStatements>,
}

impl FormatRuleWithOptions<RIfStatement> for FormatRIfStatement {
    type Options = FormatRIfStatementOptions;

    fn with_options(mut self, options: Self::Options) -> Self {
        self.braced_statements = options.braced_statements;
        self
    }
}

impl FormatNodeRule<RIfStatement> for FormatRIfStatement {
    fn fmt_fields(&self, node: &RIfStatement, f: &mut RFormatter) -> FormatResult<()> {
        let RIfStatementFields {
            if_token,
            l_paren_token,
            condition,
            r_paren_token,
            consequence,
            else_clause,
        } = node.as_fields();

        // Compute `braced_statements` if we are on a top level if statement,
        // otherwise use the passed through `braced_statements`, like if we are on the
        // 2nd `if` statement of `if (condition) 1 else if (condition) 2`.
        let braced_statements = match self.braced_statements {
            Some(braced_statements) => braced_statements,
            None => compute_braced_statements(node)?,
        };

        // It's important that the `else_clause` end up in the same `group()` as the rest
        // of the if statement, so we `format_once()` it to be evaluated once we are
        // inside the `group()`
        let else_clause = format_once(|f| {
            if let Some(else_clause) = else_clause {
                // Local patch: keep `else` on its own line if it was written that way
                if matches!(braced_statements, BracedStatements::Never)
                    && else_clause.else_token()?.has_leading_newline()
                {
                    write!(f, [hard_line_break()])?;
                } else {
                    write!(f, [space()])?;
                }
                write!(
                    f,
                    [
                        else_clause
                            .format()
                            .with_options(FormatRElseClauseOptions { braced_statements })
                    ]
                )?;
            }

            Ok(())
        });

        // Local patch: an unbraced single-call body keeps its original placement,
        // either on the same line as `if (cond)` or indented on the next line.
        let consequence = consequence?;
        let consequence = format_once(|f| {
            if matches!(braced_statements, BracedStatements::Never) {
                write_unbraced_body(&consequence, f)
            } else {
                write!(
                    f,
                    [
                        space(),
                        FormatIfBody::new_consequence(&consequence, braced_statements)
                    ]
                )
            }
        });

        write!(
            f,
            [group(&format_args![
                if_token.format(),
                space(),
                l_paren_token.format(),
                group(&soft_block_indent(&condition.format())),
                r_paren_token.format(),
                consequence,
                else_clause
            ])]
        )
    }
}

/// Determine if braced expressions should be forced within this if statement
///
/// We must decide if the if statement is simple enough to potentially stay on a single
/// line:
/// - Any existing newline forces multiline
/// - A braced `consequence` or `alternative` forces multiline
/// - Nested if statements force multiline
///
/// Local patch: unlike upstream, the syntax position (value vs effect) is not
/// considered, so a single-line `if (cond) a else b` statement stays unbraced
/// wherever it appears, as long as it fits within `line-width`.
///
/// That ends up resulting in the following scenarios:
///
/// ## The `consequence` or `alternative` has a leading newline
///
/// ```r
/// # Before
/// x <- if (cond)
///   consequence
///
/// x <- if (cond) consequence else
///   alternative
///
/// # After
/// x <- if (cond) {
///   consequence
/// }
///
/// x <- if (cond) {
///   consequence
/// } else {
///   alternative
/// }
/// ```
///
/// ## The `else` token has a leading newline
///
/// ```r
/// # Before
/// {
///   if (condition) 1
///   else 2
/// }
///
/// # After
/// {
///   if (condition) {
///     1
///   } else {
///     2
///   }
/// }
/// ```
///
/// ## The `consequence` or `alternative` has braced expressions
///
/// ```r
/// # Before
/// x <- if (cond) { consequence } else alternative
/// x <- if (cond) consequence else { alternative }
///
/// # After
/// x <- if (cond) {
///   consequence
/// } else {
///   alternative
/// }
/// ```
///
/// ## The `consequence` or `alternative` is another if statement
///
/// ```r
/// # Before
/// x <- if (cond) if (cond) consequence
/// #              |----consequence----|
///
/// # After
/// # Note that we don't `Force` the inner if to be braced, because short
/// # ifs would be allowed there if the user wants to write it like that to begin with.
/// x <- if (cond) {
///   if (cond) consequence
/// }
///
/// # Before
/// x <- if (cond) consequence1 else if (cond) consequence2
/// #                                |-----alternative----|
///
/// # After
/// x <- if (cond) {
///   consequence1
/// } else if (cond) {
///   consequence2
/// }
/// ```
fn compute_braced_statements(node: &RIfStatement) -> SyntaxResult<BracedStatements> {
    let consequence = node.consequence()?;

    // Local patch: when every branch is a single function call, never brace,
    // even if a call spans several lines. Line breaks before each body and
    // before `else` are kept as written, so an `else` only ends up on its own
    // line if it already was (which R only accepts inside `{}`).
    if all_branches_are_calls(node)? {
        return Ok(BracedStatements::Never);
    }

    if consequence.syntax().has_leading_newline() {
        return Ok(BracedStatements::Force);
    }
    if matches!(consequence, AnyRExpression::RBracedStatements(_)) {
        return Ok(BracedStatements::Force);
    }
    if matches!(consequence, AnyRExpression::RIfStatement(_)) {
        // Disallow `if (condition) if (condition) 1` as that is too complex.
        // Also shortcircuits recursion nicely.
        // Notably we don't pass through `Force` to the inner if statement as well,
        // it gets to compute its own `BracedStatements` value.
        return Ok(BracedStatements::Force);
    }

    if let Some(else_clause) = node.else_clause() {
        let else_token = else_clause.else_token()?;

        if else_token.has_leading_newline() {
            return Ok(BracedStatements::Force);
        }

        let alternative = else_clause.alternative()?;

        if alternative.syntax().has_leading_newline() {
            return Ok(BracedStatements::Force);
        }
        if matches!(alternative, AnyRExpression::RBracedStatements(_)) {
            return Ok(BracedStatements::Force);
        }
        if matches!(alternative, AnyRExpression::RIfStatement(_)) {
            // Disallow `if (condition) 1 else if (condition) 2 else 3` as that is too complex.
            // Also shortcircuits recursion nicely.
            return Ok(BracedStatements::Force);
        }
    };

    Ok(BracedStatements::IfGroupBreaks)
}

/// Local patch: is every branch of this `if` / `else if` / `else` chain a single,
/// unbraced function call?
fn all_branches_are_calls(node: &RIfStatement) -> SyntaxResult<bool> {
    if !matches!(node.consequence()?, AnyRExpression::RCall(_)) {
        return Ok(false);
    }
    let Some(else_clause) = node.else_clause() else {
        return Ok(true);
    };
    match else_clause.alternative()? {
        AnyRExpression::RCall(_) => Ok(true),
        AnyRExpression::RIfStatement(alternative) => all_branches_are_calls(&alternative),
        _ => Ok(false),
    }
}

/// Local patch: write `body` after a space, or on the next line, indented, if it
/// started on its own line in the source.
pub(crate) fn write_unbraced_body(
    body: &AnyRExpression,
    f: &mut Formatter<RFormatContext>,
) -> FormatResult<()> {
    if body.syntax().has_leading_newline() {
        write!(f, [indent(&format_args![hard_line_break(), body.format()])])
    } else {
        write!(f, [space(), body.format()])
    }
}

pub(crate) struct FormatIfBody<'a> {
    node: &'a AnyRExpression,
    braced_statements: BracedStatements,
    if_body_kind: IfBodyKind,
}

impl<'a> FormatIfBody<'a> {
    pub(crate) fn new_consequence(
        node: &'a AnyRExpression,
        braced_statements: BracedStatements,
    ) -> Self {
        Self {
            node,
            braced_statements,
            if_body_kind: IfBodyKind::Consequence,
        }
    }

    pub(crate) fn new_alternative(
        node: &'a AnyRExpression,
        braced_statements: BracedStatements,
    ) -> Self {
        Self {
            node,
            braced_statements,
            if_body_kind: IfBodyKind::Alternative,
        }
    }
}

#[derive(Debug, Copy, Clone, Default)]
pub(crate) enum BracedStatements {
    Force,
    #[default]
    IfGroupBreaks,
    /// Local patch: never add braces (single-call body, no `else`)
    Never,
}

pub(crate) enum IfBodyKind {
    /// The body attached to `if (condition)`
    Consequence,
    /// The body attached to `else`
    Alternative,
}

impl Format<RFormatContext> for FormatIfBody<'_> {
    fn fmt(&self, f: &mut Formatter<RFormatContext>) -> FormatResult<()> {
        match self.node {
            // Body already has braces, just format it
            AnyRExpression::RBracedStatements(node) => {
                write!(f, [node.format()])
            }
            // Body is an `alternative` that is another if statement, pass through
            // pre computed `braced_statements` (will be `BracedStatements::Force`)
            //
            // ```r
            // if (TRUE) 1 else if (TRUE) 2
            // #               |-----------|
            // ```
            AnyRExpression::RIfStatement(node)
                if matches!(self.if_body_kind, IfBodyKind::Alternative) =>
            {
                debug_assert!(matches!(
                    self.braced_statements,
                    BracedStatements::Force | BracedStatements::Never
                ));
                write!(
                    f,
                    [node.format().with_options(FormatRIfStatementOptions {
                        braced_statements: Some(self.braced_statements)
                    })]
                )
            }
            // Body does not have braces yet
            node => match self.braced_statements {
                BracedStatements::Force => write!(
                    f,
                    [
                        token("{"),
                        block_indent(&format_args![&node.format()]),
                        token("}")
                    ]
                ),
                BracedStatements::IfGroupBreaks => write!(
                    f,
                    [
                        if_group_breaks(&token("{")),
                        soft_block_indent(&format_args![&node.format()]),
                        if_group_breaks(&token("}"))
                    ]
                ),
                BracedStatements::Never => write!(f, [node.format()]),
            },
        }
    }
}

// NOTE: If this ends up being useful for more than if statements, we can move it to
// `air_r_syntax` as `syntax_node_ext.rs`
// Unused since the local single-line-if patch; kept to ease rebasing on upstream.
#[allow(dead_code)]
trait SyntaxPositionExt {
    /// Compute the [SyntaxPosition] of a node
    ///
    /// [SyntaxPosition] is an attempt to take a very simple syntax based approach to
    /// determine whether a node is in a _value_ or an _effect_ position.
    ///
    /// - [SyntaxPosition::Value]s are assigned, are used as inputs to functions, and
    ///   are returned from `RBracedStatements` scopes.
    ///
    /// - [SyntaxPosition::Effect]s are statements that are typically used for their side
    ///   effects, such as calling `cat()`, or performing an assignment like `x <- 5`.
    ///
    /// An [SyntaxPosition::Effect] is either:
    ///
    /// - A statement of `RRoot`
    /// - A statement of `RBracedStatements`, with the exception of the last
    ///   expression statement, which is considered a [SyntaxPosition::Value],
    ///   as it is the returned value of the braced expression
    ///
    /// Everything else is considered a [SyntaxPosition::Value].
    ///
    /// ## Examples
    ///
    /// At top level
    ///
    /// ```r
    /// 1 + 1 # Effect
    /// ```
    ///
    /// Direct children of `{}`
    ///
    /// ```r
    /// fn <- function() {
    ///   fn() # Effect
    ///   cat("hi") # Effect
    ///   fn() # Value, last child of `{}`
    /// }
    /// ```
    ///
    /// Additional examples of [SyntaxPosition::Value] positions
    ///
    /// ```r
    /// x <- <value>
    /// fun(<value>)
    /// function(x = <value>)
    /// map(xs, function() <value>)
    /// ```
    fn position(&self) -> SyntaxPosition;
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)]
enum SyntaxPosition {
    Value,
    Effect,
}

impl SyntaxPositionExt for RSyntaxNode {
    fn position(&self) -> SyntaxPosition {
        let Some(statement) = self.parent().and_then(RExpressionStatement::cast) else {
            // If our direct parent isn't an `RExpressionStatement`, we are
            // definitely a `Value`
            return SyntaxPosition::Value;
        };

        let Some(statements) = statement.parent::<RStatementList>() else {
            // Would be unexpected since an `RExpressionStatement` always lives in an
            // `RStatementList`, but we'd rather not crash if we are wrong
            return SyntaxPosition::Value;
        };

        // Statement of `RRoot`, this is an `Effect`
        if statements.parent::<RRoot>().is_some() {
            return SyntaxPosition::Effect;
        }

        // Otherwise, statement of `RBracedStatements`. If this is the last
        // expression statement, it is a `Value`, otherwise it is an `Effect`.
        //
        // Note that we have to skip over trailing `REmptyStatement`s that we
        // expect will be removed, such as:
        //
        // ```r
        // {
        //   if (a) 1
        //   ;
        // }
        // ```
        let Some(last) = statements
            .iter()
            .rev()
            .find_map(|statement| match statement {
                AnyRStatement::REmptyStatement(_) => None,
                AnyRStatement::RExpressionStatement(statement) => Some(statement),
            })
        else {
            // Would be unexpected to not find any expression statements, since
            // we just checked that `statement` is a child of this, but we'd
            // rather not crash if we are wrong
            return SyntaxPosition::Value;
        };

        if statement == last {
            SyntaxPosition::Value
        } else {
            SyntaxPosition::Effect
        }
    }
}
