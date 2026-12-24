package checker

type limits map[string]int

var (
	enabled = true

	// features lists the members each library adds.
	features = map[string][]string{
		"Array": {
			"at",
		},
		"ErrorConstructor": {
			"isError",
		},
		"Date": {
			"toTemporalInstant",
		},
	}

	defaults limits = limits{"depth": 5}
)
