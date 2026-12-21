// Package lookup provides a zero-dependency CGO_ENABLED=0 Go SDK
// wrapping the standalone graphula-lookup CLI's canonical JSON contract.
package lookup

import (
	"bufio"
	"bytes"
	"encoding/json"
	"fmt"
	"io"
	"os"
	"os/exec"
	"sort"
	"strings"
	"sync"
)

// Client invokes a graphula-lookup binary.
type Client struct {
	Bin string
}

// NewClient returns a client using GRAPHULA_LOOKUP_BIN if set, otherwise "graphula-lookup".
func NewClient(bin string) *Client {
	if bin == "" {
		if envBin := os.Getenv("GRAPHULA_LOOKUP_BIN"); envBin != "" {
			bin = envBin
		} else {
			bin = "graphula-lookup"
		}
	}
	return &Client{Bin: bin}
}

type NeighborMatch struct {
	ID        string  `json:"id"`
	X         string  `json:"x"`
	Y         string  `json:"y"`
	RegimeID  int     `json:"regime_id"`
	Verdict   string  `json:"verdict"`
	DistL2    float64 `json:"dist_l2"`
	CliffDist float64 `json:"cliff_dist"`
}

type LocateReport struct {
	Schema                    string          `json:"schema"`
	Kind                      string          `json:"kind"`
	Status                    string          `json:"status"`
	RegimeID                  *int            `json:"regime_id"`
	Verdict                   *string         `json:"verdict"`
	CrowdK                    int             `json:"crowd_k"`
	NearestCliffDist          *float64        `json:"nearest_cliff_dist"`
	NearestCliffTargetVerdict *string         `json:"nearest_cliff_target_verdict"`
	CliffViolations           int             `json:"cliff_violations"`
	Neighbors                 []NeighborMatch `json:"neighbors"`
}

type PartialInterval struct {
	RegimeID int    `json:"regime_id"`
	Verdict  string `json:"verdict"`
	Lo       string `json:"lo"`
	Hi       string `json:"hi"`
	CrowdK   int    `json:"crowd_k"`
}

type CliffThreshold struct {
	At          string `json:"at"`
	FromVerdict string `json:"from_verdict"`
	ToVerdict   string `json:"to_verdict"`
}

type PartialReport struct {
	Schema                 string            `json:"schema"`
	Kind                   string            `json:"kind"`
	Status                 string            `json:"status"`
	EarlyExit              bool              `json:"early_exit"`
	KnownAxis              string            `json:"known_axis"`
	KnownValue             string            `json:"known_value"`
	MissingAxis            *string           `json:"missing_axis"`
	Verdict                *string           `json:"verdict"`
	PossibleVerdicts       []string          `json:"possible_verdicts"`
	CrowdKUnion            int               `json:"crowd_k_union"`
	ConditionalEntropyBits float64           `json:"conditional_entropy_bits"`
	CrossingIntervals      []PartialInterval `json:"crossing_intervals"`
	CliffThresholds        []CliffThreshold  `json:"cliff_thresholds"`
}

type CliffBandHit struct {
	ID            string  `json:"id"`
	X             string  `json:"x"`
	Y             string  `json:"y"`
	RegimeID      int     `json:"regime_id"`
	Verdict       string  `json:"verdict"`
	TargetVerdict string  `json:"target_verdict"`
	CliffDist     float64 `json:"cliff_dist"`
}

type CliffBandReport struct {
	Schema    string         `json:"schema"`
	Kind      string         `json:"kind"`
	Status    string         `json:"status"`
	Eps       string         `json:"eps"`
	TotalHits int            `json:"total_hits"`
	Hits      []CliffBandHit `json:"hits"`
}

type CounterfactualReport struct {
	Schema                string          `json:"schema"`
	Kind                  string          `json:"kind"`
	Status                string          `json:"status"`
	AlreadyInTarget       bool            `json:"already_in_target"`
	SourceRegimeID        *int            `json:"source_regime_id"`
	SourceVerdict         *string         `json:"source_verdict"`
	TargetRegimeID        *int            `json:"target_regime_id"`
	TargetVerdict         string          `json:"target_verdict"`
	TargetPoint           []string        `json:"target_point"`
	Delta                 []float64       `json:"delta"`
	L2Dist                *float64        `json:"l2_dist"`
	L1Dist                *float64        `json:"l1_dist"`
	CertifiedTargetRegime bool            `json:"certified_target_regime"`
	Neighbors             []NeighborMatch `json:"neighbors"`
}

type BenchReport struct {
	Schema                string  `json:"schema"`
	Kind                  string  `json:"kind"`
	GraphID               string  `json:"graph_id"`
	NRecords              int     `json:"n_records"`
	NQueries              int     `json:"n_queries"`
	NRegimes              int     `json:"n_regimes"`
	InDomainRecords       int     `json:"in_domain_records"`
	OutsideScopeRecords   int     `json:"outside_scope_records"`
	BuildMs               float64 `json:"build_ms"`
	LocateAvgUs           float64 `json:"locate_avg_us"`
	LocateP50Us           float64 `json:"locate_p50_us"`
	LocateP99Us           float64 `json:"locate_p99_us"`
	NeighborsK5AvgUs      float64 `json:"neighbors_k5_avg_us"`
	NeighborsK5RawAvgUs   float64 `json:"neighbors_k5_raw_avg_us"`
	CliffViolations       int     `json:"cliff_violations"`
	PartialAvgUs          float64 `json:"partial_avg_us"`
	PartialEarlyExitRate  float64 `json:"partial_early_exit_rate"`
	PartialFalseCertainty int     `json:"partial_false_certainty"`
	CliffBandEps          string  `json:"cliff_band_eps"`
	CliffBandAvgUs        float64 `json:"cliff_band_avg_us"`
	CliffBandHits         int     `json:"cliff_band_hits"`
	CounterfactualAvgUs   float64 `json:"counterfactual_avg_us"`
}

type RegimeStats struct {
	RegimeID       int    `json:"regime_id"`
	Verdict        string `json:"verdict"`
	CrowdK         int    `json:"crowd_k"`
	GridDim        int    `json:"grid_dim"`
	CliffEdgeCount int    `json:"cliff_edge_count"`
	XMin           string `json:"x_min"`
	XMax           string `json:"x_max"`
	YMin           string `json:"y_min"`
	YMax           string `json:"y_max"`
}

type StatsReport struct {
	Schema              string        `json:"schema"`
	Kind                string        `json:"kind"`
	GraphID             string        `json:"graph_id"`
	AxisX               string        `json:"axis_x"`
	AxisY               string        `json:"axis_y"`
	XMin                string        `json:"x_min"`
	XMax                string        `json:"x_max"`
	YMin                string        `json:"y_min"`
	YMax                string        `json:"y_max"`
	NRecords            int           `json:"n_records"`
	InDomainRecords     int           `json:"in_domain_records"`
	OutsideScopeRecords int           `json:"outside_scope_records"`
	NRegimes            int           `json:"n_regimes"`
	NCliffs             int           `json:"n_cliffs"`
	Regimes             []RegimeStats `json:"regimes"`
}

type BatchLocateQuery struct {
	X   string `json:"x"`
	Y   string `json:"y"`
	K   *int   `json:"k,omitempty"`
	Tag string `json:"tag,omitempty"`
}

type BatchLocateReport struct {
	Schema  string         `json:"schema"`
	Kind    string         `json:"kind"`
	Count   int            `json:"count"`
	Results []LocateReport `json:"results"`
}

type BatchPartialQuery struct {
	Axis string
	Val  string
}

type BatchPartialReport struct {
	Schema  string          `json:"schema"`
	Kind    string          `json:"kind"`
	Count   int             `json:"count"`
	Results []PartialReport `json:"results"`
}

type ReloadReport struct {
	Schema string      `json:"schema"`
	Kind   string      `json:"kind"`
	Status string      `json:"status"`
	Stats  StatsReport `json:"stats"`
}

type BoxCliffHit struct {
	CliffEdgeIndex int    `json:"cliff_edge_index"`
	LeftVerdict    string `json:"left_verdict"`
	RightVerdict   string `json:"right_verdict"`
}

type BoxQueryReport struct {
	Schema                 string             `json:"schema"`
	Kind                   string             `json:"kind"`
	GraphID                string             `json:"graph_id"`
	Status                 string             `json:"status"`
	Invariant              bool               `json:"invariant"`
	Escalate               bool               `json:"escalate"`
	FastPathLocked         bool               `json:"fast_path_locked"`
	PartiallyOutsideDomain bool               `json:"partially_outside_domain"`
	XMin                   string             `json:"x_min"`
	XMax                   string             `json:"x_max"`
	YMin                   string             `json:"y_min"`
	YMax                   string             `json:"y_max"`
	Verdict                *string            `json:"verdict"`
	CenterVerdict          *string            `json:"center_verdict"`
	ReachableVerdicts      []string           `json:"reachable_verdicts"`
	VerdictShares          map[string]float64 `json:"verdict_shares"`
	BoxEntropyBits         float64            `json:"box_entropy_bits"`
	CenterCliffDist        *float64           `json:"center_cliff_dist"`
	CrossedCliffs          []BoxCliffHit      `json:"crossed_cliffs"`
}

type Cond3DBoxReport struct {
	Schema                 string             `json:"schema"`
	Kind                   string             `json:"kind"`
	GraphID                string             `json:"graph_id"`
	Status                 string             `json:"status"`
	Invariant              bool               `json:"invariant"`
	Escalate               bool               `json:"escalate"`
	FastPathLocked         bool               `json:"fast_path_locked"`
	PartiallyOutsideDomain bool               `json:"partially_outside_domain"`
	XMin                   string             `json:"x_min"`
	XMax                   string             `json:"x_max"`
	YMin                   string             `json:"y_min"`
	YMax                   string             `json:"y_max"`
	ZMin                   string             `json:"z_min"`
	ZMax                   string             `json:"z_max"`
	Verdict                *string            `json:"verdict"`
	CenterVerdict          *string            `json:"center_verdict"`
	ReachableVerdicts      []string           `json:"reachable_verdicts"`
	VerdictShares          map[string]float64 `json:"verdict_shares"`
	BoxEntropyBits         float64            `json:"box_entropy_bits"`
	CrossingRules          []string           `json:"crossing_rules"`
}

type PolicyUpdateReport struct {
	Schema               string  `json:"schema"`
	Kind                 string  `json:"kind"`
	OldGraphID           string  `json:"old_graph_id"`
	NewGraphID           string  `json:"new_graph_id"`
	NRecords             int     `json:"n_records"`
	CellsTotal           int     `json:"cells_total"`
	CellsSkippedLocked   int     `json:"cells_skipped_locked"`
	RecordsSkippedLocked int     `json:"records_skipped_locked"`
	RecordsReclassified  int     `json:"records_reclassified"`
	RecordsFlipped       int     `json:"records_flipped"`
	BucketsTotal         int     `json:"buckets_total"`
	BucketsReused        int     `json:"buckets_reused"`
	BucketsRebuilt       int     `json:"buckets_rebuilt"`
	ElapsedUs            float64 `json:"elapsed_us"`
}

type Cond3DPolicyUpdateReport struct {
	Schema               string  `json:"schema"`
	Kind                 string  `json:"kind"`
	OldGraphID           string  `json:"old_graph_id"`
	NewGraphID           string  `json:"new_graph_id"`
	NRecords             int     `json:"n_records"`
	CellsTotal           int     `json:"cells_total"`
	CellsSkippedLocked   int     `json:"cells_skipped_locked"`
	RecordsSkippedLocked int     `json:"records_skipped_locked"`
	RecordsReclassified  int     `json:"records_reclassified"`
	RecordsFlipped       int     `json:"records_flipped"`
	BucketsTotal         int     `json:"buckets_total"`
	BucketsReused        int     `json:"buckets_reused"`
	BucketsRebuilt       int     `json:"buckets_rebuilt"`
	ElapsedUs            float64 `json:"elapsed_us"`
}

type FlippedRecord struct {
	ID           string   `json:"id"`
	X            string   `json:"x"`
	Y            string   `json:"y"`
	OldRegimeID  int      `json:"old_regime_id"`
	NewRegimeID  int      `json:"new_regime_id"`
	OldVerdict   string   `json:"old_verdict"`
	NewVerdict   string   `json:"new_verdict"`
	OldCliffDist *float64 `json:"old_cliff_dist"`
	NewCliffDist *float64 `json:"new_cliff_dist"`
}

type FragileRecord struct {
	ID            string   `json:"id"`
	X             string   `json:"x"`
	Y             string   `json:"y"`
	RegimeID      int      `json:"regime_id"`
	Verdict       string   `json:"verdict"`
	TargetVerdict string   `json:"target_verdict"`
	OldCliffDist  *float64 `json:"old_cliff_dist"`
	NewCliffDist  *float64 `json:"new_cliff_dist"`
}

type AtlasDiffReport struct {
	Schema              string          `json:"schema"`
	Kind                string          `json:"kind"`
	OldGraphID          string          `json:"old_graph_id"`
	NewGraphID          string          `json:"new_graph_id"`
	Eps                 string          `json:"eps"`
	NRecords            int             `json:"n_records"`
	FlippedCount        int             `json:"flipped_count"`
	FlipRate            float64         `json:"flip_rate"`
	UnchangedCount      int             `json:"unchanged_count"`
	EnteredDomainCount  int             `json:"entered_domain_count"`
	ExitedDomainCount   int             `json:"exited_domain_count"`
	OutsideBothCount    int             `json:"outside_both_count"`
	NewlyNearCliffCount int             `json:"newly_near_cliff_count"`
	LeftCliffBandCount  int             `json:"left_cliff_band_count"`
	StillNearCliffCount int             `json:"still_near_cliff_count"`
	TransitionMatrix    map[string]int  `json:"transition_matrix"`
	FlippedSample       []FlippedRecord `json:"flipped_sample"`
	NewlyFragileSample  []FragileRecord `json:"newly_fragile_sample"`
}

type MultiSliceResult struct {
	SliceID          string   `json:"slice_id"`
	AxisX            string   `json:"axis_x"`
	AxisY            string   `json:"axis_y"`
	Status           string   `json:"status"`
	EarlyExit        bool     `json:"early_exit"`
	RegimeID         *int     `json:"regime_id"`
	Verdict          *string  `json:"verdict"`
	PossibleVerdicts []string `json:"possible_verdicts"`
	MissingAxes      []string `json:"missing_axes"`
}

type MultiNeighborMatch struct {
	ID          string            `json:"id"`
	Axes        map[string]string `json:"axes"`
	Verdict     *string           `json:"verdict"`
	RegimeTuple map[string]int    `json:"regime_tuple"`
	DistL2      float64           `json:"dist_l2"`
}

type MultiLocateReport struct {
	Schema               string               `json:"schema"`
	Kind                 string               `json:"kind"`
	MultiID              string               `json:"multi_id"`
	CombineMode          string               `json:"combine_mode"`
	Status               string               `json:"status"`
	EarlyExit            bool                 `json:"early_exit"`
	Verdict              *string              `json:"verdict"`
	PossibleVerdicts     []string             `json:"possible_verdicts"`
	ActiveSlices         int                  `json:"active_slices"`
	MissingAxes          []string             `json:"missing_axes"`
	MissingCircumstances []string             `json:"missing_circumstances"`
	CrowdKJoint          int                  `json:"crowd_k_joint"`
	CliffViolations      int                  `json:"cliff_violations"`
	Slices               []MultiSliceResult   `json:"slices"`
	Neighbors            []MultiNeighborMatch `json:"neighbors"`
}

type BoundaryMiningItem struct {
	Schema                  string            `json:"schema"`
	ID                      string            `json:"id"`
	Params                  map[string]string `json:"params"`
	RegimeID                int               `json:"regime_id"`
	Verdict                 string            `json:"verdict"`
	TargetVerdict           string            `json:"target_verdict"`
	CliffDist               float64           `json:"cliff_dist"`
	CertifiedTargetRegime   bool              `json:"certified_target_regime"`
	CounterfactualParams    map[string]string `json:"counterfactual_params"`
	L2Dist                  *float64          `json:"l2_dist"`
	L1Dist                  *float64          `json:"l1_dist"`
	SameRegimeNeighborIDs   []string          `json:"same_regime_neighbor_ids"`
	TargetRegimeNeighborIDs []string          `json:"target_regime_neighbor_ids"`
}

type BoundaryMiningReport struct {
	Schema         string               `json:"schema"`
	Kind           string               `json:"kind"`
	GraphID        string               `json:"graph_id"`
	Eps            string               `json:"eps"`
	TotalBandHits  int                  `json:"total_band_hits"`
	MinedCount     int                  `json:"mined_count"`
	CertifiedCount int                  `json:"certified_count"`
	Items          []BoundaryMiningItem `json:"items"`
}

type CompileRulesReport struct {
	Schema   string `json:"schema"`
	Kind     string `json:"kind"`
	GraphID  string `json:"graph_id"`
	NRegimes int    `json:"n_regimes"`
	NCliffs  int    `json:"n_cliffs"`
	Out      string `json:"out"`
}

type Cond3DSliceReport struct {
	Schema    string          `json:"schema"`
	Kind      string          `json:"kind"`
	GraphID   string          `json:"graph_id"`
	CriticalZ []string        `json:"critical_z"`
	Atlas     json.RawMessage `json:"atlas"`
}

type Cond3DNeighbor struct {
	ID      string   `json:"id"`
	X       string   `json:"x"`
	Y       string   `json:"y"`
	Z       string   `json:"z"`
	Dist    float64  `json:"dist"`
	Verdict string   `json:"verdict"`
	Tags    []string `json:"tags"`
}

type Cond3DLocateReport struct {
	Schema              string           `json:"schema"`
	Kind                string           `json:"kind"`
	GraphID             string           `json:"graph_id"`
	Status              string           `json:"status"`
	X                   string           `json:"x"`
	Y                   string           `json:"y"`
	Z                   string           `json:"z"`
	Verdict             *string          `json:"verdict"`
	RuleIdx             *int             `json:"rule_idx"`
	ZSlabIndex          *int             `json:"z_slab_index"`
	ZSlabMin            *string          `json:"z_slab_min"`
	ZSlabMax            *string          `json:"z_slab_max"`
	SliceRegimeID       *int             `json:"slice_regime_id"`
	SliceCliffDist      *float64         `json:"slice_cliff_dist"`
	SliceNearestVerdict *string          `json:"slice_nearest_verdict"`
	CliffViolations     int              `json:"cliff_violations"`
	Neighbors           []Cond3DNeighbor `json:"neighbors"`
}

type SliceInterval1D struct {
	Lo       string `json:"lo"`
	Hi       string `json:"hi"`
	LoClosed bool   `json:"lo_closed"`
	HiClosed bool   `json:"hi_closed"`
	Verdict  string `json:"verdict"`
}

type Cond3DPartialReport struct {
	Schema            string            `json:"schema"`
	Kind              string            `json:"kind"`
	GraphID           string            `json:"graph_id"`
	Status            string            `json:"status"`
	EarlyExit         bool              `json:"early_exit"`
	Verdict           *string           `json:"verdict"`
	ReachableVerdicts []string          `json:"reachable_verdicts"`
	MissingAxes       []string          `json:"missing_axes"`
	Intervals1DAxis   *string           `json:"intervals_1d_axis"`
	Intervals1D       []SliceInterval1D `json:"intervals_1d"`
}

type Cond3DSlabFlip struct {
	SlabIndex    int    `json:"slab_index"`
	ZMin         string `json:"z_min"`
	ZMax         string `json:"z_max"`
	RecordCount  int    `json:"record_count"`
	FlippedCount int    `json:"flipped_count"`
}

type Cond3DFlippedRecord struct {
	ID         string  `json:"id"`
	X          string  `json:"x"`
	Y          string  `json:"y"`
	Z          string  `json:"z"`
	OldVerdict *string `json:"old_verdict"`
	NewVerdict *string `json:"new_verdict"`
}

type Cond3DDiffReport struct {
	Schema              string                `json:"schema"`
	Kind                string                `json:"kind"`
	OldGraphID          string                `json:"old_graph_id"`
	NewGraphID          string                `json:"new_graph_id"`
	Eps                 string                `json:"eps"`
	NRecords            int                   `json:"n_records"`
	FlippedCount        int                   `json:"flipped_count"`
	FlipRate            float64               `json:"flip_rate"`
	UnchangedCount      int                   `json:"unchanged_count"`
	EnteredDomainCount  int                   `json:"entered_domain_count"`
	ExitedDomainCount   int                   `json:"exited_domain_count"`
	OutsideBothCount    int                   `json:"outside_both_count"`
	NewlyNearCliffCount int                   `json:"newly_near_cliff_count"`
	LeftCliffBandCount  int                   `json:"left_cliff_band_count"`
	StillNearCliffCount int                   `json:"still_near_cliff_count"`
	TransitionMatrix    map[string]int        `json:"transition_matrix"`
	SlabFlips           []Cond3DSlabFlip      `json:"slab_flips"`
	FlippedSample       []Cond3DFlippedRecord `json:"flipped_sample"`
}

type Cond3DCounterfactualReport struct {
	Schema                string           `json:"schema"`
	Kind                  string           `json:"kind"`
	GraphID               string           `json:"graph_id"`
	Status                string           `json:"status"`
	CertifiedTargetRegime bool             `json:"certified_target_regime"`
	Query                 []string         `json:"query"`
	QueryVerdict          *string          `json:"query_verdict"`
	TargetVerdict         string           `json:"target_verdict"`
	TargetPoint           []string         `json:"target_point"`
	Delta                 []string         `json:"delta"`
	L2Dist                *float64         `json:"l2_dist"`
	L1Dist                *float64         `json:"l1_dist"`
	Neighbors             []Cond3DNeighbor `json:"neighbors"`
}

type Cond3DBenchReport struct {
	Schema               string  `json:"schema"`
	Kind                 string  `json:"kind"`
	GraphID              string  `json:"graph_id"`
	NRecords             int     `json:"n_records"`
	NQueries             int     `json:"n_queries"`
	CriticalZCount       int     `json:"critical_z_count"`
	BuildMs              float64 `json:"build_ms"`
	LocateAvgUs          float64 `json:"locate_avg_us"`
	Knn5RawAvgUs         float64 `json:"knn5_raw_avg_us"`
	PartialAvgUs         float64 `json:"partial_avg_us"`
	PartialEarlyExitRate float64 `json:"partial_early_exit_rate"`
	CliffViolations      int     `json:"cliff_violations"`
}

func (c *Client) runJSON(args []string, dst any) error {
	cmd := exec.Command(c.Bin, args...)
	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		return fmt.Errorf("graphula-lookup %v failed: %w: %s", args, err, stderr.String())
	}
	if err := json.Unmarshal(stdout.Bytes(), dst); err != nil {
		return fmt.Errorf("failed decoding JSON from graphula-lookup %v: %w", args, err)
	}
	return nil
}

func (c *Client) Locate(atlasPath, recordsPath, x, y string, k int, tag string) (*LocateReport, error) {
	args := []string{"locate", "--atlas", atlasPath, "--x", x, "--y", y, "--k", fmt.Sprintf("%d", k), "--json"}
	if recordsPath != "" {
		args = append(args, "--records", recordsPath)
	}
	if tag != "" {
		args = append(args, "--tag", tag)
	}
	var rep LocateReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) Partial(atlasPath, recordsPath, axisFlag, val string) (*PartialReport, error) {
	if axisFlag != "--x" && axisFlag != "--y" {
		return nil, fmt.Errorf("axisFlag must be --x or --y, got %q", axisFlag)
	}
	args := []string{"partial", "--atlas", atlasPath, axisFlag, val, "--json"}
	if recordsPath != "" {
		args = append(args, "--records", recordsPath)
	}
	var rep PartialReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) CliffBand(atlasPath, recordsPath, eps string, limit int) (*CliffBandReport, error) {
	args := []string{"cliff-band", "--atlas", atlasPath, "--records", recordsPath, "--eps", eps, "--limit", fmt.Sprintf("%d", limit), "--json"}
	var rep CliffBandReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) Counterfactual(atlasPath, recordsPath, x, y, target string, k int) (*CounterfactualReport, error) {
	args := []string{"counterfactual", "--atlas", atlasPath, "--x", x, "--y", y, "--target", target, "--k", fmt.Sprintf("%d", k), "--json"}
	if recordsPath != "" {
		args = append(args, "--records", recordsPath)
	}
	var rep CounterfactualReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) Bench(atlasPath string, nRecords, nQueries int, eps string) (*BenchReport, error) {
	args := []string{
		"bench", "--atlas", atlasPath,
		"--n-records", fmt.Sprintf("%d", nRecords),
		"--n-queries", fmt.Sprintf("%d", nQueries),
		"--eps", eps, "--json",
	}
	var rep BenchReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) Stats(atlasPath, recordsPath string) (*StatsReport, error) {
	args := []string{"stats", "--atlas", atlasPath, "--json"}
	if recordsPath != "" {
		args = append(args, "--records", recordsPath)
	}
	var rep StatsReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func appendSortedKVFlags(args []string, flag string, kv map[string]string) []string {
	if len(kv) == 0 {
		return args
	}
	keys := make([]string, 0, len(kv))
	for k := range kv {
		keys = append(keys, k)
	}
	sort.Strings(keys)
	for _, k := range keys {
		args = append(args, flag, fmt.Sprintf("%s=%s", k, kv[k]))
	}
	return args
}

func (c *Client) DiffAtlas(oldAtlasPath, newAtlasPath, recordsPath, eps string, limit int, outHTML string) (*AtlasDiffReport, error) {
	args := []string{
		"diff-atlas",
		"--old-atlas", oldAtlasPath,
		"--new-atlas", newAtlasPath,
		"--records", recordsPath,
		"--eps", eps,
		"--limit", fmt.Sprintf("%d", limit),
		"--json",
	}
	if outHTML != "" {
		args = append(args, "--out-html", outHTML)
	}
	var rep AtlasDiffReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) MultiLocate(manifestPath, recordsPath string, axes, circumstances map[string]string, k int) (*MultiLocateReport, error) {
	args := []string{"multi-locate", "--manifest", manifestPath, "--k", fmt.Sprintf("%d", k), "--json"}
	if recordsPath != "" {
		args = append(args, "--records", recordsPath)
	}
	args = appendSortedKVFlags(args, "--axis", axes)
	args = appendSortedKVFlags(args, "--circumstance", circumstances)
	var rep MultiLocateReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) MultiPartial(manifestPath string, axes, circumstances map[string]string) (*MultiLocateReport, error) {
	args := []string{"multi-partial", "--manifest", manifestPath, "--json"}
	args = appendSortedKVFlags(args, "--axis", axes)
	args = appendSortedKVFlags(args, "--circumstance", circumstances)
	var rep MultiLocateReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) MineBoundary(atlasPath, recordsPath, eps string, limit int, target string, k int) (*BoundaryMiningReport, error) {
	args := []string{
		"mine-boundary",
		"--atlas", atlasPath,
		"--records", recordsPath,
		"--eps", eps,
		"--limit", fmt.Sprintf("%d", limit),
		"--k", fmt.Sprintf("%d", k),
		"--json",
	}
	if target != "" {
		args = append(args, "--target", target)
	}
	var rep BoundaryMiningReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) CompileRules(rulesPath, outPath string) (*CompileRulesReport, error) {
	if outPath != "" {
		args := []string{"compile-rules", "--rules", rulesPath, "--out", outPath, "--json"}
		var rep CompileRulesReport
		if err := c.runJSON(args, &rep); err != nil {
			return nil, err
		}
		return &rep, nil
	}
	args := []string{"compile-rules", "--rules", rulesPath}
	var rawAtlas struct {
		Schema      string            `json:"schema"`
		GraphID     string            `json:"graph_id"`
		Regimes     []json.RawMessage `json:"regimes"`
		Adjacencies []json.RawMessage `json:"adjacencies"`
	}
	if err := c.runJSON(args, &rawAtlas); err != nil {
		return nil, err
	}
	return &CompileRulesReport{
		Schema:   rawAtlas.Schema,
		Kind:     "compile_rules",
		GraphID:  rawAtlas.GraphID,
		NRegimes: len(rawAtlas.Regimes),
		NCliffs:  len(rawAtlas.Adjacencies),
	}, nil
}

func (c *Client) Cond3DSlice(specPath, axisFlag, val, outAtlas string) (*Cond3DSliceReport, error) {
	if axisFlag != "--x" && axisFlag != "--y" && axisFlag != "--z" {
		return nil, fmt.Errorf("axisFlag must be --x, --y, or --z, got %q", axisFlag)
	}
	args := []string{"cond3d-slice", "--spec", specPath, axisFlag, val, "--json"}
	if outAtlas != "" {
		args = append(args, "--out-atlas", outAtlas)
	}
	var rep Cond3DSliceReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) Cond3DLocate(specPath, recordsPath, x, y, z string, k int) (*Cond3DLocateReport, error) {
	return c.Cond3DLocateWithTag(specPath, recordsPath, x, y, z, k, "")
}

func (c *Client) Cond3DLocateWithTag(specPath, recordsPath, x, y, z string, k int, tag string) (*Cond3DLocateReport, error) {
	args := []string{"cond3d-locate", "--spec", specPath, "--x", x, "--y", y, "--z", z, "--k", fmt.Sprintf("%d", k), "--json"}
	if recordsPath != "" {
		args = append(args, "--records", recordsPath)
	}
	if tag != "" {
		args = append(args, "--tag", tag)
	}
	var rep Cond3DLocateReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) BoxQuery(atlasPath, xMin, xMax, yMin, yMax string) (*BoxQueryReport, error) {
	args := []string{"box-query", "--atlas", atlasPath, "--x-min", xMin, "--x-max", xMax, "--y-min", yMin, "--y-max", yMax, "--json"}
	var rep BoxQueryReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) Cond3DBox(specPath, xMin, xMax, yMin, yMax, zMin, zMax string) (*Cond3DBoxReport, error) {
	args := []string{"cond3d-box", "--spec", specPath, "--x-min", xMin, "--x-max", xMax, "--y-min", yMin, "--y-max", yMax, "--z-min", zMin, "--z-max", zMax, "--json"}
	var rep Cond3DBoxReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) Cond3DPartial(specPath, x, y, z string) (*Cond3DPartialReport, error) {
	args := []string{"cond3d-partial", "--spec", specPath, "--json"}
	if x != "" {
		args = append(args, "--x", x)
	}
	if y != "" {
		args = append(args, "--y", y)
	}
	if z != "" {
		args = append(args, "--z", z)
	}
	var rep Cond3DPartialReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) Cond3DDiff(oldSpecPath, newSpecPath, recordsPath, eps string, limit int) (*Cond3DDiffReport, error) {
	args := []string{
		"cond3d-diff",
		"--old-spec", oldSpecPath,
		"--new-spec", newSpecPath,
		"--records", recordsPath,
		"--json",
	}
	if eps != "" {
		args = append(args, "--eps", eps)
	}
	if limit > 0 {
		args = append(args, "--limit", fmt.Sprintf("%d", limit))
	}
	var rep Cond3DDiffReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) Cond3DCounterfactual(specPath, recordsPath, x, y, z, target string, k int) (*Cond3DCounterfactualReport, error) {
	args := []string{
		"cond3d-counterfactual",
		"--spec", specPath,
		"--x", x,
		"--y", y,
		"--z", z,
		"--target", target,
		"--k", fmt.Sprintf("%d", k),
		"--json",
	}
	if recordsPath != "" {
		args = append(args, "--records", recordsPath)
	}
	var rep Cond3DCounterfactualReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (c *Client) Cond3DBench(specPath string, nRecords, nQueries int) (*Cond3DBenchReport, error) {
	args := []string{
		"cond3d-bench",
		"--spec", specPath,
		"--n-records", fmt.Sprintf("%d", nRecords),
		"--n-queries", fmt.Sprintf("%d", nQueries),
		"--json",
	}
	var rep Cond3DBenchReport
	if err := c.runJSON(args, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

type lockedBuffer struct {
	mu  sync.Mutex
	buf bytes.Buffer
}

func (b *lockedBuffer) Write(p []byte) (int, error) {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.buf.Write(p)
}

func (b *lockedBuffer) String() string {
	b.mu.Lock()
	defer b.mu.Unlock()
	return b.buf.String()
}

// Session maintains a persistent `graphula-lookup serve --jsonl` worker for low-latency Go calls.
type Session struct {
	mu      sync.Mutex
	cmd     *exec.Cmd
	stdin   io.WriteCloser
	reader  *bufio.Reader
	stderr  lockedBuffer
	waitErr error
	closed  bool
}

func (c *Client) OpenSession(atlasPath, recordsPath string) (*Session, error) {
	args := []string{"serve", "--atlas", atlasPath, "--jsonl"}
	if recordsPath != "" {
		args = append(args, "--records", recordsPath)
	}
	cmd := exec.Command(c.Bin, args...)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return nil, err
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		_ = stdin.Close()
		return nil, err
	}
	s := &Session{
		cmd:    cmd,
		stdin:  stdin,
		reader: bufio.NewReader(stdout),
	}
	cmd.Stderr = &s.stderr
	if err := cmd.Start(); err != nil {
		_ = stdin.Close()
		_ = stdout.Close()
		return nil, fmt.Errorf("failed starting graphula-lookup serve: %w", err)
	}
	return s, nil
}

func (s *Session) reapLocked() string {
	if !s.closed {
		s.closed = true
		_ = s.stdin.Close()
		s.waitErr = s.cmd.Wait()
	}
	return strings.TrimSpace(s.stderr.String())
}

type sessionErrorEnvelope struct {
	Kind   string `json:"kind"`
	Status string `json:"status"`
	Error  string `json:"error"`
}

func (s *Session) call(req any, dst any) error {
	line, err := json.Marshal(req)
	if err != nil {
		return err
	}
	line = append(line, '\n')
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.closed {
		return fmt.Errorf("lookup session is closed")
	}
	if _, err := s.stdin.Write(line); err != nil {
		stderrMsg := s.reapLocked()
		return fmt.Errorf("write failed: %w (%s)", err, stderrMsg)
	}
	resp, err := s.reader.ReadBytes('\n')
	if err != nil {
		stderrMsg := s.reapLocked()
		return fmt.Errorf("read failed: %w (%s)", err, stderrMsg)
	}
	trimmed := bytes.TrimSpace(resp)
	var env sessionErrorEnvelope
	if err := json.Unmarshal(trimmed, &env); err == nil && (env.Kind == "error" || env.Status == "error") {
		return fmt.Errorf("lookup request failed: %s", env.Error)
	}
	return json.Unmarshal(trimmed, dst)
}

func (s *Session) Locate(x, y string, k int, tag string) (*LocateReport, error) {
	req := map[string]any{"op": "locate", "x": x, "y": y, "k": k}
	if tag != "" {
		req["tag"] = tag
	}
	var rep LocateReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Session) Partial(knownAxis, val string) (*PartialReport, error) {
	if knownAxis != "x" && knownAxis != "y" {
		return nil, fmt.Errorf("knownAxis must be \"x\" or \"y\", got %q", knownAxis)
	}
	req := map[string]any{"op": "partial"}
	req[knownAxis] = val
	var rep PartialReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Session) CliffBand(eps string, limit int) (*CliffBandReport, error) {
	req := map[string]any{"op": "cliff_band", "eps": eps, "limit": limit}
	var rep CliffBandReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Session) Counterfactual(x, y, target string, k int) (*CounterfactualReport, error) {
	req := map[string]any{"op": "counterfactual", "x": x, "y": y, "target": target, "k": k}
	var rep CounterfactualReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Session) Stats() (*StatsReport, error) {
	req := map[string]any{"op": "stats"}
	var rep StatsReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Session) BatchLocate(queries []BatchLocateQuery, defaultK int) (*BatchLocateReport, error) {
	if queries == nil {
		queries = []BatchLocateQuery{}
	}
	req := map[string]any{"op": "batch_locate", "k": defaultK, "queries": queries}
	var rep BatchLocateReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Session) BatchPartial(queries []BatchPartialQuery) (*BatchPartialReport, error) {
	wire := make([]map[string]any, len(queries))
	for i, q := range queries {
		if q.Axis != "x" && q.Axis != "y" {
			return nil, fmt.Errorf("queries[%d].Axis must be \"x\" or \"y\", got %q", i, q.Axis)
		}
		wire[i] = map[string]any{q.Axis: q.Val}
	}
	req := map[string]any{"op": "batch_partial", "queries": wire}
	var rep BatchPartialReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

// Reload atomically replaces the worker index. An empty atlasPath reuses the
// current atlas; an empty recordsPath clears records (passing JSON null). On any
// error the prior live index stays active.
func (s *Session) Reload(atlasPath, recordsPath string) (*ReloadReport, error) {
	req := map[string]any{"op": "reload"}
	if atlasPath != "" {
		req["atlas"] = atlasPath
	}
	if recordsPath == "" {
		req["records"] = nil
	} else {
		req["records"] = recordsPath
	}
	var rep ReloadReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Session) BoxQuery(xMin, xMax, yMin, yMax string) (*BoxQueryReport, error) {
	req := map[string]any{"op": "box_query", "x_min": xMin, "x_max": xMax, "y_min": yMin, "y_max": yMax}
	var rep BoxQueryReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Session) UpdateAtlas(atlasPath string) (*PolicyUpdateReport, error) {
	req := map[string]any{"op": "update_atlas", "atlas": atlasPath}
	var rep PolicyUpdateReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Session) Close() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.closed {
		return nil
	}
	s.closed = true
	_ = s.stdin.Close()
	if err := s.cmd.Wait(); err != nil {
		s.waitErr = err
		return fmt.Errorf("session exited with error: %w (%s)", err, strings.TrimSpace(s.stderr.String()))
	}
	return nil
}

// Cond3DSession maintains a persistent `graphula-lookup serve --cond3d --jsonl` worker.
type Cond3DSession struct {
	mu      sync.Mutex
	cmd     *exec.Cmd
	stdin   io.WriteCloser
	reader  *bufio.Reader
	stderr  lockedBuffer
	waitErr error
	closed  bool
}

func (c *Client) OpenCond3DSession(specPath, recordsPath string) (*Cond3DSession, error) {
	args := []string{"serve", "--cond3d", specPath, "--jsonl"}
	if recordsPath != "" {
		args = append(args, "--records", recordsPath)
	}
	cmd := exec.Command(c.Bin, args...)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return nil, err
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		_ = stdin.Close()
		return nil, err
	}
	s := &Cond3DSession{
		cmd:    cmd,
		stdin:  stdin,
		reader: bufio.NewReader(stdout),
	}
	cmd.Stderr = &s.stderr
	if err := cmd.Start(); err != nil {
		_ = stdin.Close()
		_ = stdout.Close()
		return nil, fmt.Errorf("failed starting graphula-lookup cond3d serve: %w", err)
	}
	return s, nil
}

func (s *Cond3DSession) reapLocked() string {
	if !s.closed {
		s.closed = true
		_ = s.stdin.Close()
		s.waitErr = s.cmd.Wait()
	}
	return strings.TrimSpace(s.stderr.String())
}

func (s *Cond3DSession) call(req any, dst any) error {
	line, err := json.Marshal(req)
	if err != nil {
		return err
	}
	line = append(line, '\n')
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.closed {
		return fmt.Errorf("cond3d session is closed")
	}
	if _, err := s.stdin.Write(line); err != nil {
		stderrMsg := s.reapLocked()
		return fmt.Errorf("write failed: %w (%s)", err, stderrMsg)
	}
	resp, err := s.reader.ReadBytes('\n')
	if err != nil {
		stderrMsg := s.reapLocked()
		return fmt.Errorf("read failed: %w (%s)", err, stderrMsg)
	}
	trimmed := bytes.TrimSpace(resp)
	var env sessionErrorEnvelope
	if err := json.Unmarshal(trimmed, &env); err == nil && (env.Kind == "error" || env.Status == "error") {
		return fmt.Errorf("cond3d request failed: %s", env.Error)
	}
	return json.Unmarshal(trimmed, dst)
}

func (s *Cond3DSession) Locate(x, y, z string, k int, tag string) (*Cond3DLocateReport, error) {
	req := map[string]any{"op": "cond3d_locate", "x": x, "y": y, "z": z, "k": k}
	if tag != "" {
		req["tag"] = tag
	}
	var rep Cond3DLocateReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Cond3DSession) Partial(x, y, z string) (*Cond3DPartialReport, error) {
	req := map[string]any{"op": "cond3d_partial"}
	if x != "" {
		req["x"] = x
	}
	if y != "" {
		req["y"] = y
	}
	if z != "" {
		req["z"] = z
	}
	var rep Cond3DPartialReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Cond3DSession) BoxQuery(xMin, xMax, yMin, yMax, zMin, zMax string) (*Cond3DBoxReport, error) {
	req := map[string]any{
		"op":    "cond3d_box",
		"x_min": xMin,
		"x_max": xMax,
		"y_min": yMin,
		"y_max": yMax,
		"z_min": zMin,
		"z_max": zMax,
	}
	var rep Cond3DBoxReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Cond3DSession) Counterfactual(x, y, z, target string, k int) (*Cond3DCounterfactualReport, error) {
	req := map[string]any{"op": "cond3d_counterfactual", "x": x, "y": y, "z": z, "target": target, "k": k}
	var rep Cond3DCounterfactualReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Cond3DSession) UpdateSpec(specPath string) (*Cond3DPolicyUpdateReport, error) {
	req := map[string]any{"op": "update_spec", "spec": specPath}
	var rep Cond3DPolicyUpdateReport
	if err := s.call(req, &rep); err != nil {
		return nil, err
	}
	return &rep, nil
}

func (s *Cond3DSession) Close() error {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.closed {
		return nil
	}
	s.closed = true
	_ = s.stdin.Close()
	if err := s.cmd.Wait(); err != nil {
		s.waitErr = err
		return fmt.Errorf("cond3d session exited with error: %w (%s)", err, strings.TrimSpace(s.stderr.String()))
	}
	return nil
}

func (c *Client) runBatchEvalStdin(args []string, rowsJSONL []byte) (map[string]any, error) {
	cmd := exec.Command(c.Bin, args...)
	cmd.Stdin = bytes.NewReader(rowsJSONL)
	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		return nil, fmt.Errorf("graphula-lookup batch-eval failed: %w (%s)", err, strings.TrimSpace(stderr.String()))
	}
	var out map[string]any
	if err := json.Unmarshal(stdout.Bytes(), &out); err != nil {
		return nil, fmt.Errorf("decode batch-eval json: %w", err)
	}
	return out, nil
}

// BatchEval2D pipes nested {id, circumstances?, params, uncertainty?} JSONL feature rows
// via stdin to `graphula-lookup batch-eval --atlas ... --input - --json`.
func (c *Client) BatchEval2D(atlasPath, comparePath string, rowsJSONL []byte, driftedOnly bool) (map[string]any, error) {
	args := []string{"batch-eval", "--atlas", atlasPath, "--input", "-"}
	if comparePath != "" {
		args = append(args, "--compare", comparePath)
	}
	if driftedOnly {
		args = append(args, "--drifted-only")
	}
	args = append(args, "--json")
	return c.runBatchEvalStdin(args, rowsJSONL)
}

// BatchEval3D pipes nested {id, circumstances?, params, uncertainty?} JSONL feature rows
// via stdin to `graphula-lookup batch-eval --spec ... --input - --json`.
func (c *Client) BatchEval3D(specPath, comparePath string, rowsJSONL []byte, driftedOnly bool) (map[string]any, error) {
	args := []string{"batch-eval", "--spec", specPath, "--input", "-"}
	if comparePath != "" {
		args = append(args, "--compare", comparePath)
	}
	if driftedOnly {
		args = append(args, "--drifted-only")
	}
	args = append(args, "--json")
	return c.runBatchEvalStdin(args, rowsJSONL)
}

func (c *Client) runJSONStdin(args []string, stdinData []byte) (map[string]any, error) {
	cmd := exec.Command(c.Bin, args...)
	if stdinData != nil {
		cmd.Stdin = bytes.NewReader(stdinData)
	}
	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	if err := cmd.Run(); err != nil {
		return nil, fmt.Errorf("graphula-lookup %v failed: %w (%s)", args, err, strings.TrimSpace(stderr.String()))
	}
	var out map[string]any
	if err := json.Unmarshal(stdout.Bytes(), &out); err != nil {
		return nil, fmt.Errorf("decode json: %w", err)
	}
	return out, nil
}

// ConvexQuery evaluates an exact 2D convex polygon against an atlas.
func (c *Client) ConvexQuery(atlasPath string, polygonJSON []byte) (map[string]any, error) {
	return c.runJSONStdin([]string{"convex-query", "--atlas", atlasPath, "--polygon-file", "-", "--json"}, polygonJSON)
}

// Calibrate2D computes a split-conformal 2D uncertainty region (box, diamond, or hull).
func (c *Client) Calibrate2D(axisX, axisY, alpha, shape string, pairsJSONL []byte) (map[string]any, error) {
	args := []string{"calibrate", "--dim", "2", "--axis-x", axisX, "--axis-y", axisY, "--alpha", alpha, "--shape", shape, "--input", "-", "--json"}
	return c.runJSONStdin(args, pairsJSONL)
}

// TierEval3D evaluates coarse-to-fine discrete tier rows against a conditional 3D spec.
func (c *Client) TierEval3D(specPath, tiersPath string, rowsJSONL []byte) (map[string]any, error) {
	args := []string{"tier-eval", "--spec", specPath, "--tiers", tiersPath, "--input", "-", "--json"}
	return c.runJSONStdin(args, rowsJSONL)
}

// ExtractFacets deterministically extracts schema facets with quote provenance from text.
func (c *Client) ExtractFacets(schemaPath, docID, specPath string, docText []byte) (map[string]any, error) {
	args := []string{"extract", "--schema", schemaPath, "--input", "-", "--id", docID}
	if specPath != "" {
		args = append(args, "--spec", specPath)
	}
	args = append(args, "--json")
	return c.runJSONStdin(args, docText)
}
