package checker

import "sync"

var getFeatureMap = sync.OnceValue(func() map[string][]featureMapEntry {
	return map[string][]featureMapEntry{
		"BigInt": {
			{lib: "es2020", props: []string{}},
		},
		"Error": {
			{lib: "es2022", props: []string{"cause"}},
		},
		"ErrorConstructor": {
			{lib: "esnext", props: []string{"isError"}},
		},
		"DisposableStack": {
			{lib: "esnext", props: []string{}},
		},
		"Date": {
			{lib: "esnext", props: []string{"toTemporalInstant"}},
		},
	}
})
