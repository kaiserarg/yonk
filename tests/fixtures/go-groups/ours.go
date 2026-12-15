package colors

// Palette entries.
const (
	Red  = "#f00"
	Blue = "#00f"
	Green = "#0f0"
)

var (
	defaultColor = Red
	darkMode     = false
)

type (
	Name string
	Hex  = string
	RGB  [3]uint8
)

func Lookup(n Name) Hex {
	return Hex(n)
}
