package conf

import "testing"

func TestParse(t *testing.T) {
	if Parse("a = 1")["a"] != "1" {
		t.Fatal("Parse")
	}
}
