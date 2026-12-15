package parser

// Options configure the parser.
type Options struct {
	EnableExperimentalFunctions bool
	EnableBinopFillModifiers    bool
	// EnableUnquotedUTF8Names allows Unicode letters and non-leading dots in unquoted names.
	EnableUnquotedUTF8Names bool
}
