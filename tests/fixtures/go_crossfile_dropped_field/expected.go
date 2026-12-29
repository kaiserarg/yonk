package main

import (
	"bytes"
	"testing"

	"github.com/prometheus/common/promslog"
	"github.com/stretchr/testify/require"
)

func TestSetFeatureListOptions_ExperimentalFunctions(t *testing.T) {
	var output bytes.Buffer
	logger := promslog.New(&promslog.Config{Writer: &output})
	c := &flagConfig{featureList: []string{"promql-experimental-functions"}}
	require.NoError(t, c.setFeatureListOptions(logger))
	require.True(t, c.parserOpts.EnableExperimentalFunctions)
}

func TestSetFeatureListOptions_UnquotedUTF8Names(t *testing.T) {
	for _, enabled := range []bool{false, true} {
		c := &flagConfig{}
		if enabled {
			c.featureList = []string{"promql-unquoted-utf8-names"}
		}
		require.NoError(t, c.setFeatureListOptions(promslog.NewNopLogger()))
		require.Equal(t, enabled, c.parserOpts.EnableUnquotedUTF8Names)
	}
}

func TestSetFeatureListOptions_OTLPDeltaToCumulativeDeprecated(t *testing.T) {
	var output bytes.Buffer
	logger := promslog.New(&promslog.Config{Writer: &output})
	c := &flagConfig{featureList: []string{"otlp-deltatocumulative"}}
	require.NoError(t, c.setFeatureListOptions(logger))

	require.True(t, c.web.ConvertOTLPDelta)
	require.Contains(t, output.String(), "deprecated")
}
