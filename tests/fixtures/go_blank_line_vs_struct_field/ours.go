package parser

import "github.com/prometheus/prometheus/promql/parser/posrange"

// AggregateExpr represents an aggregation operation on a Vector.
type AggregateExpr struct {
	Op       ItemType // The used aggregation operation.
	Expr     Expr     // The Vector expression over which is aggregated.
	Param    Expr     // Parameter used by some aggregators.
	Grouping []string // The labels by which to group the Vector.
	Without  bool     // Whether to drop the given labels rather than keep them.

	unquotedUTF8Names bool // Whether the printer can emit unquoted Unicode letters and dots in names.

	PosRange posrange.PositionRange
}

// BinaryExpr represents a binary expression between two child expressions.
type BinaryExpr struct {
	Op       ItemType // The operation of the expression.
	LHS, RHS Expr     // The operands on the respective sides of the operator.

	// If a comparison operator, return 0/1 rather than filtering.
	ReturnBool bool

	unquotedUTF8Names bool // Whether the printer can emit unquoted Unicode letters and dots in names.
}
