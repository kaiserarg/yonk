package colors

// Palette entries.
const (
	Red  = "#f00"
	Blue = "#00f"
)

var (
	defaultColor = Red
)

type (
	Name string
	Hex  = string
)

func Lookup(n Name) Hex {
	return Hex(n)
}
