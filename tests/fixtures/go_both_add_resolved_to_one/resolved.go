package parser

import "strings"

// writeLabels prints a label list.
func writeLabels(b *strings.Builder, ss []string) {
	for i, s := range ss {
		if i > 0 {
			b.WriteString(", ")
		}
		if labelNameRequiresQuoting(s) {
			s = "\"" + s + "\""
		}
		b.WriteString(s)
	}
}

func labelNameRequiresQuoting(s string) bool {
	if s == "" {
		return true
	}
	for i, r := range s {
		if (i == 0 && !isNameStart(r)) || (i > 0 && !isNameContinue(r)) {
			return true
		}
	}
	return false
}
