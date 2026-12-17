package report

import (
	"fmt"
	"io"
	"strings"

	"github.com/acme/alpha"
	"github.com/acme/gamma"
	"github.com/acme/omega"
)

func Values() string {
	return fmt.Sprint(os.Args, alpha.Value, omega.Value)
}
