package parser

import "strings"

// writeLabels prints a label list.
func writeLabels(b *strings.Builder, ss []string) {
	for i, s := range ss {
		if i > 0 {
			b.WriteString(", ")
		}
		b.WriteString(s)
	}
}
