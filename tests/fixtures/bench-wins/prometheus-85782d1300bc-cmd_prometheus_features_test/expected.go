// Copyright The Prometheus Authors
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
// http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

package main

func TestSetFeatureListOptions_MetadataDefaultTimeRange(t *testing.T) {
	for _, tc := range []struct {
		name      string
		features  []string
		flagValue model.Duration
		want      time.Duration
		wantErr   string
	}{
		{name: "disabled", flagValue: model.Duration(time.Hour)},
		{name: "enabled", features: []string{"metadata-default-time-range"}, flagValue: model.Duration(30 * time.Minute), want: 30 * time.Minute},
		{name: "enabled with zero range", features: []string{"metadata-default-time-range"}, wantErr: "--web.metadata.default-time-range must be greater than 0 when metadata-default-time-range is enabled; got 0s"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			c := &flagConfig{featureList: tc.features, metadataDefaultTimeRange: tc.flagValue}
			err := c.setFeatureListOptions(promslog.NewNopLogger())
			if tc.wantErr != "" {
				require.EqualError(t, err, tc.wantErr)
				return
			}
			require.NoError(t, err)
			require.Equal(t, tc.want, c.web.MetadataDefaultTimeRange)
		})
	}
}

func TestSetFeatureListOptions_AutoRecordingMetadata(t *testing.T) {
	c := &flagConfig{featureList: []string{"auto-recording-metadata"}}
	require.NoError(t, c.setFeatureListOptions(promslog.NewNopLogger()))

	require.True(t, c.enableAutoRecordingMetadata)
}

