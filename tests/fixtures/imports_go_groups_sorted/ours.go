package report

import (
	"fmt"
	"os"
	"strings"

	"github.com/acme/alpha"
	"github.com/acme/omega"
)

func Values() string {
	return fmt.Sprint(os.Args, alpha.Value, omega.Value)
}
