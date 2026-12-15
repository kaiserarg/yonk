# Go: one agent moves a function, the other edits it

Base defines `Price` before the `Item` type. One agent moves `Price` to the end of the file without changing it; the other adds a negative-amount branch to `Price` in place.

Run it from this folder:

```bash
git merge-file -p -L ours -L base -L theirs ours.go base.go theirs.go
yonk merge -o merged.go base.go ours.go theirs.go
```

## Git: 1 conflict

`git merge-file` exits 1 (one conflict) and prints:

```go
package shop

import "fmt"

<<<<<<< ours
=======
func Price(cents int) string {
	if cents < 0 {
		return "-" + Price(-cents)
	}
	return fmt.Sprintf("$%d.%02d", cents/100, cents%100)
}

>>>>>>> theirs
type Item struct {
	Name  string
	Cents int
}

func Label(it Item) string {
	return it.Name
}

func Price(cents int) string {
	return fmt.Sprintf("$%d.%02d", cents/100, cents%100)
}
```

## Yonk: clean

`yonk merge` exits 0 and writes this to `merged.go`:

```go
package shop

import "fmt"

type Item struct {
	Name  string
	Cents int
}

func Label(it Item) string {
	return it.Name
}

func Price(cents int) string {
	if cents < 0 {
		return "-" + Price(-cents)
	}
	return fmt.Sprintf("$%d.%02d", cents/100, cents%100)
}
```

Git sees a deletion on one side and an edit of the same lines on the other, so it conflicts (and leaves the old copy of `Price` at the bottom, so even resolving "take theirs" in the hunk gives a duplicate function). Yonk matches `Price` by name in all three versions: ours changed only its position, theirs changed only its body, so the result is the edited body at the new position.

`bash ../run.sh` runs every example and prints the conflict counts side by side.
