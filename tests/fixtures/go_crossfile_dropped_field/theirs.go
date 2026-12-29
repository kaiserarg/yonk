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

func TestSetFeatureListOptions_OTLPDeltaToCumulativeDeprecated(t *testing.T) {
	var output bytes.Buffer
	logger := promslog.New(&promslog.Config{Writer: &output})
	c := &flagConfig{featureList: []string{"otlp-deltatocumulative"}}
	require.NoError(t, c.setFeatureListOptions(logger))

	require.True(t, c.web.ConvertOTLPDelta)
	require.Contains(t, output.String(), "deprecated")
}
