package render

import "testing"

func TestBanner(t *testing.T) {
	if Banner() != "hi" {
		t.Fatal("banner")
	}
}
