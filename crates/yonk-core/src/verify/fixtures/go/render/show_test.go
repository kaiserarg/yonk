package render

import "testing"

func TestShow(t *testing.T) {
	if Show(zero()) == "" {
		t.Fatal("show")
	}
}
