package lookup

import (
	"path/filepath"
	"strings"
	"testing"
)

func fixturePath(name string) string {
	return filepath.Join("..", "..", "fixtures", name)
}

func TestLocatePartialCliffBandCounterfactualAndSession(t *testing.T) {
	c := NewClient("")
	atlas := fixturePath("tiered-slo-atlas2d.json")
	records := fixturePath("sample-records.jsonl")

	loc, err := c.Locate(atlas, records, "10", "10", 5, "")
	if err != nil {
		t.Fatalf("Locate failed: %v", err)
	}
	if loc.Status != "determined" || loc.Verdict == nil || *loc.Verdict != "healthy" || loc.CliffViolations != 0 {
		t.Fatalf("unexpected locate response: %+v", loc)
	}
	if len(loc.Neighbors) == 0 {
		t.Fatalf("expected same-regime neighbors")
	}

	detPart, err := c.Partial(atlas, records, "--y", "80")
	if err != nil {
		t.Fatalf("Partial determined failed: %v", err)
	}
	if detPart.Status != "determined" || !detPart.EarlyExit || detPart.Verdict == nil || *detPart.Verdict != "shed" {
		t.Fatalf("expected early-exit shed, got: %+v", detPart)
	}

	unresPart, err := c.Partial(atlas, records, "--x", "50")
	if err != nil {
		t.Fatalf("Partial unresolved failed: %v", err)
	}
	if unresPart.Status != "unresolved" || unresPart.EarlyExit || len(unresPart.PossibleVerdicts) < 2 {
		t.Fatalf("expected unresolved slice, got: %+v", unresPart)
	}

	cb, err := c.CliffBand(atlas, records, "5", 20)
	if err != nil {
		t.Fatalf("CliffBand failed: %v", err)
	}
	if cb.TotalHits == 0 || len(cb.Hits) == 0 {
		t.Fatalf("expected cliff-band hits, got: %+v", cb)
	}

	cf, err := c.Counterfactual(atlas, records, "5", "5", "shed", 3)
	if err != nil {
		t.Fatalf("Counterfactual failed: %v", err)
	}
	if cf.Status != "determined" || !cf.CertifiedTargetRegime || cf.AlreadyInTarget {
		t.Fatalf("unexpected counterfactual: %+v", cf)
	}

	// Persistent streaming session
	sess, err := c.OpenSession(atlas, records)
	if err != nil {
		t.Fatalf("OpenSession failed: %v", err)
	}
	defer func() { _ = sess.Close() }()

	sloc, err := sess.Locate("95", "10", 3, "")
	if err != nil {
		t.Fatalf("Session.Locate failed: %v", err)
	}
	if sloc.Status != "determined" || *sloc.Verdict != "shed" || sloc.CliffViolations != 0 {
		t.Fatalf("unexpected session locate: %+v", sloc)
	}
	spart, err := sess.Partial("y", "80")
	if err != nil {
		t.Fatalf("Session.Partial failed: %v", err)
	}
	if !spart.EarlyExit || *spart.Verdict != "shed" {
		t.Fatalf("unexpected session partial: %+v", spart)
	}
	scb, err := sess.CliffBand("5", 10)
	if err != nil || scb.TotalHits == 0 {
		t.Fatalf("Session.CliffBand failed: cb=%+v err=%v", scb, err)
	}
	scf, err := sess.Counterfactual("5", "5", "shed", 3)
	if err != nil || !scf.CertifiedTargetRegime {
		t.Fatalf("Session.Counterfactual failed: cf=%+v err=%v", scf, err)
	}
	sst, err := sess.Stats()
	if err != nil || sst.Kind != "stats" || sst.NRegimes != 6 {
		t.Fatalf("Session.Stats failed: st=%+v err=%v", sst, err)
	}
	if err := sess.Close(); err != nil {
		t.Fatalf("Session.Close failed: %v", err)
	}

	st, err := c.Stats(atlas, records)
	if err != nil || st.NRegimes != 6 || st.InDomainRecords == 0 {
		t.Fatalf("Client.Stats failed: st=%+v err=%v", st, err)
	}

	// Fail-closed negative check: out-of-scope query returns outsideScope
	oos, err := c.Locate(atlas, records, "150", "50", 3, "")
	if err != nil {
		t.Fatalf("Locate OOS failed: %v", err)
	}
	if oos.Status != "outsideScope" {
		t.Fatalf("expected outsideScope, got: %+v", oos)
	}

	// Fail-closed negative check: unknown target verdict errors
	if _, err := c.Counterfactual(atlas, records, "5", "5", "bogus", 3); err == nil || !strings.Contains(err.Error(), "unknown target verdict") {
		t.Fatalf("expected unknown target verdict error, got: %v", err)
	}
}

func TestSessionErrorRecoveryAndRace(t *testing.T) {
	c := NewClient("")
	atlas := fixturePath("tiered-slo-atlas2d.json")
	records := fixturePath("sample-records.jsonl")

	sess, err := c.OpenSession(atlas, records)
	if err != nil {
		t.Fatalf("OpenSession failed: %v", err)
	}
	defer func() { _ = sess.Close() }()

	// Bad k (-1) returns structured error without killing worker
	if _, err := sess.Locate("10", "10", -1, ""); err == nil || !strings.Contains(err.Error(), "out of valid usize range") {
		t.Fatalf("expected structured k range error, got: %v", err)
	}
	// Invalid axis rejected client-side before sending
	if _, err := sess.Partial("bogus", "10"); err == nil || !strings.Contains(err.Error(), "knownAxis") {
		t.Fatalf("expected knownAxis validation error, got: %v", err)
	}
	// Subsequent valid Locate on the exact same session must succeed!
	okLoc, err := sess.Locate("10", "10", 3, "")
	if err != nil || okLoc.Status != "determined" || *okLoc.Verdict != "healthy" {
		t.Fatalf("expected live session recovery after error, got loc=%+v err=%v", okLoc, err)
	}
	if err := sess.Close(); err != nil {
		t.Fatalf("Session.Close failed: %v", err)
	}

	// Nonexistent atlas startup error captured cleanly with zero race
	missSess, err := c.OpenSession(fixturePath("missing-atlas.json"), "")
	if err == nil {
		if _, err := missSess.Locate("10", "10", 3, ""); err == nil || !strings.Contains(err.Error(), "failed to read atlas") {
			t.Fatalf("expected stderr read error on missing atlas, got: %v", err)
		}
		if err := missSess.Close(); err != nil {
			t.Fatalf("expected idempotent Close after reap, got: %v", err)
		}
	}
}

func TestSessionBatchOpsAndAtomicReload(t *testing.T) {
	c := NewClient("")
	tieredAtlas := fixturePath("tiered-slo-atlas2d.json")
	obliqueAtlas := fixturePath("oblique-risk-atlas2d.json")
	records := fixturePath("sample-records.jsonl")

	sess, err := c.OpenSession(tieredAtlas, records)
	if err != nil {
		t.Fatalf("OpenSession failed: %v", err)
	}
	defer func() { _ = sess.Close() }()

	k1 := 1
	bl, err := sess.BatchLocate([]BatchLocateQuery{
		{X: "10", Y: "10"},
		{X: "95", Y: "10", K: &k1},
		{X: "150", Y: "50"},
	}, 3)
	if err != nil {
		t.Fatalf("BatchLocate failed: %v", err)
	}
	if bl.Kind != "batch_locate" || bl.Count != 3 || len(bl.Results) != 3 {
		t.Fatalf("unexpected batch_locate envelope: %+v", bl)
	}
	if *bl.Results[0].Verdict != "healthy" || *bl.Results[1].Verdict != "shed" || len(bl.Results[1].Neighbors) > 1 || bl.Results[2].Status != "outsideScope" {
		t.Fatalf("unexpected batch_locate results: %+v", bl.Results)
	}

	emptyBL, err := sess.BatchLocate(nil, 5)
	if err != nil || emptyBL.Kind != "batch_locate" || emptyBL.Count != 0 {
		t.Fatalf("expected nil BatchLocate slice to behave as empty array, got rep=%+v err=%v", emptyBL, err)
	}

	bp, err := sess.BatchPartial([]BatchPartialQuery{
		{Axis: "y", Val: "80"},
		{Axis: "x", Val: "50"},
	})
	if err != nil {
		t.Fatalf("BatchPartial failed: %v", err)
	}
	if bp.Kind != "batch_partial" || bp.Count != 2 || !bp.Results[0].EarlyExit || *bp.Results[0].Verdict != "shed" || bp.Results[1].EarlyExit {
		t.Fatalf("unexpected batch_partial results: %+v", bp)
	}

	// Failed reload must leave prior live index intact
	if _, err := sess.Reload(fixturePath("missing-atlas.json"), ""); err == nil || !strings.Contains(err.Error(), "failed to read atlas") {
		t.Fatalf("expected missing-atlas reload error, got: %v", err)
	}
	stillAlive, err := sess.Stats()
	if err != nil || stillAlive.NRegimes != 6 || stillAlive.InDomainRecords == 0 {
		t.Fatalf("expected original 6-regime index to stay alive after failed reload: st=%+v err=%v", stillAlive, err)
	}

	// Valid reload onto oblique-risk atlas with empty records swaps atomically
	reloaded, err := sess.Reload(obliqueAtlas, "")
	if err != nil {
		t.Fatalf("Reload to oblique-risk failed: %v", err)
	}
	if reloaded.Kind != "reload" || reloaded.Status != "ok" || reloaded.Stats.NRegimes != 3 || reloaded.Stats.NRecords != 0 {
		t.Fatalf("unexpected reload report: %+v", reloaded)
	}

	// Subsequent queries see the newly reloaded oblique atlas
	reloc, err := sess.Locate("50", "50", 2, "")
	if err != nil || reloc.Status != "determined" {
		t.Fatalf("expected determined locate after reload, got loc=%+v err=%v", reloc, err)
	}
	if err := sess.Close(); err != nil {
		t.Fatalf("Close failed: %v", err)
	}
}

func TestDiffMultiAndMineBoundary(t *testing.T) {
	c := NewClient("")
	v1 := fixturePath("tiered-slo-atlas2d.json")
	v2 := fixturePath("tiered-slo-v2-atlas2d.json")
	recs := fixturePath("sample-records.jsonl")

	diffRep, err := c.DiffAtlas(v1, v2, recs, "5", 10, "")
	if err != nil {
		t.Fatalf("DiffAtlas failed: %v", err)
	}
	if diffRep.Kind != "diff_atlas" || diffRep.FlippedCount == 0 || len(diffRep.TransitionMatrix) == 0 {
		t.Fatalf("unexpected diff report: %+v", diffRep)
	}

	manifest := fixturePath("multi-4d-fleet.json")
	multiRecs := fixturePath("multi-4d-records.jsonl")
	ml, err := c.MultiLocate(
		manifest,
		multiRecs,
		map[string]string{
			"load_pct":       "11",
			"error_rate_bps": "11",
			"queue_depth":    "11",
			"retry_rate_bps": "11",
		},
		map[string]string{"service_tier": "standard"},
		3,
	)
	if err != nil {
		t.Fatalf("MultiLocate failed: %v", err)
	}
	if ml.Status != "determined" || ml.Verdict == nil || *ml.Verdict != "healthy" || ml.CliffViolations != 0 || len(ml.Neighbors) == 0 {
		t.Fatalf("unexpected multi_locate report: %+v", ml)
	}

	mp, err := c.MultiPartial(
		manifest,
		map[string]string{"error_rate_bps": "80"},
		map[string]string{"service_tier": "standard"},
	)
	if err != nil {
		t.Fatalf("MultiPartial failed: %v", err)
	}
	if mp.Status != "determined" || !mp.EarlyExit || mp.Verdict == nil || *mp.Verdict != "shed" {
		t.Fatalf("expected early-exit shed from MultiPartial, got: %+v", mp)
	}

	// Unknown circumstance fails closed as outsideScope
	oos, err := c.MultiPartial(
		manifest,
		map[string]string{"error_rate_bps": "80"},
		map[string]string{"service_tier": "maintenance"},
	)
	if err != nil || oos.Status != "outsideScope" {
		t.Fatalf("expected outsideScope for maintenance circumstance, got rep=%+v err=%v", oos, err)
	}

	mb, err := c.MineBoundary(v1, recs, "5", 5, "", 2)
	if err != nil {
		t.Fatalf("MineBoundary failed: %v", err)
	}
	if mb.Kind != "mine_boundary" || mb.MinedCount == 0 || mb.CertifiedCount != mb.MinedCount {
		t.Fatalf("unexpected mine_boundary report: %+v", mb)
	}
}

func TestM3RulesAndCond3D(t *testing.T) {
	c := NewClient("")
	rulesCSV := fixturePath("tiered-slo-rules.csv")
	cr, err := c.CompileRules(rulesCSV, "")
	if err != nil {
		t.Fatalf("CompileRules failed: %v", err)
	}
	if cr.GraphID != "tiered-slo-csv-v1" || cr.NCliffs != 6 || cr.NRegimes == 0 {
		t.Fatalf("unexpected CompileRules report: %+v", cr)
	}

	spec3d := fixturePath("fleet-3d-policy.json")
	recs3d := fixturePath("fleet-3d-records.jsonl")

	sl, err := c.Cond3DSlice(spec3d, "--z", "50", "")
	if err != nil {
		t.Fatalf("Cond3DSlice failed: %v", err)
	}
	if sl.Kind != "cond3d_slice" || len(sl.CriticalZ) < 3 || len(sl.Atlas) == 0 {
		t.Fatalf("unexpected Cond3DSlice report: %+v", sl)
	}

	loc, err := c.Cond3DLocate(spec3d, recs3d, "20", "20", "10", 3)
	if err != nil {
		t.Fatalf("Cond3DLocate failed: %v", err)
	}
	if loc.Status != "inDomain" || loc.Verdict == nil || *loc.Verdict != "healthy" || loc.CliffViolations != 0 || len(loc.Neighbors) != 3 {
		t.Fatalf("unexpected Cond3DLocate report: %+v", loc)
	}

	partZ, err := c.Cond3DPartial(spec3d, "", "", "90")
	if err != nil {
		t.Fatalf("Cond3DPartial z=90 failed: %v", err)
	}
	if partZ.Status != "determined" || !partZ.EarlyExit || partZ.Verdict == nil || *partZ.Verdict != "shed" {
		t.Fatalf("expected shed early-exit for z=90, got %+v", partZ)
	}

	partXY, err := c.Cond3DPartial(spec3d, "10", "10", "")
	if err != nil {
		t.Fatalf("Cond3DPartial x=10,y=10 failed: %v", err)
	}
	if partXY.Status != "unresolved" || len(partXY.Intervals1D) != 2 || partXY.Intervals1D[0].Verdict != "healthy" {
		t.Fatalf("unexpected 1D intervals from Cond3DPartial: %+v", partXY)
	}
}

func TestM4Cond3DDiffCounterfactualAndBench(t *testing.T) {
	c := NewClient("")
	v1 := fixturePath("fleet-3d-policy.json")
	v2 := fixturePath("fleet-3d-v2-policy.json")
	recs := fixturePath("fleet-3d-records.jsonl")

	diff, err := c.Cond3DDiff(v1, v2, recs, "5", 20)
	if err != nil {
		t.Fatalf("Cond3DDiff failed: %v", err)
	}
	if diff.Kind != "cond3d_diff" || diff.FlippedCount != 5 || len(diff.SlabFlips) < 1 {
		t.Fatalf("unexpected Cond3DDiff report: %+v", diff)
	}

	cf, err := c.Cond3DCounterfactual(v1, recs, "20", "20", "10", "shed", 3)
	if err != nil {
		t.Fatalf("Cond3DCounterfactual failed: %v", err)
	}
	if cf.Kind != "cond3d_counterfactual" || !cf.CertifiedTargetRegime || len(cf.TargetPoint) != 3 || cf.L2Dist == nil {
		t.Fatalf("unexpected Cond3DCounterfactual report: %+v", cf)
	}

	bench, err := c.Cond3DBench(v1, 2000, 100)
	if err != nil {
		t.Fatalf("Cond3DBench failed: %v", err)
	}
	if bench.Kind != "cond3d_bench" || bench.NRecords != 2000 || bench.NQueries != 100 || bench.CliffViolations != 0 {
		t.Fatalf("unexpected Cond3DBench report: %+v", bench)
	}
}

func TestM7BoxQueriesAndLivePolicyUpdates(t *testing.T) {
	c := NewClient("")
	a1 := fixturePath("tiered-slo-atlas2d.json")
	a2 := fixturePath("tiered-slo-v2-atlas2d.json")
	r2 := fixturePath("sample-records.jsonl")

	bq, err := c.BoxQuery(a1, "5", "15", "5", "15")
	if err != nil {
		t.Fatalf("BoxQuery failed: %v", err)
	}
	if !bq.Invariant || bq.Escalate || bq.Verdict == nil || *bq.Verdict != "healthy" {
		t.Fatalf("expected invariant healthy box, got %+v", bq)
	}

	bqStrad, err := c.BoxQuery(a1, "85", "95", "5", "15")
	if err != nil || bqStrad.Invariant || !bqStrad.Escalate || len(bqStrad.CrossedCliffs) == 0 {
		t.Fatalf("expected cliff-straddling 2D box, got rep=%+v err=%v", bqStrad, err)
	}

	sess, err := c.OpenSession(a1, r2)
	if err != nil {
		t.Fatalf("OpenSession failed: %v", err)
	}
	defer func() { _ = sess.Close() }()
	sbq, err := sess.BoxQuery("5", "15", "5", "15")
	if err != nil || !sbq.Invariant {
		t.Fatalf("Session.BoxQuery failed: rep=%+v err=%v", sbq, err)
	}
	up2, err := sess.UpdateAtlas(a2)
	if err != nil || up2.Kind != "policy_update" || up2.NewGraphID != "tiered-slo-policy-v2" {
		t.Fatalf("Session.UpdateAtlas failed: rep=%+v err=%v", up2, err)
	}

	s1 := fixturePath("fleet-3d-policy.json")
	s2 := fixturePath("fleet-3d-v2-policy.json")
	r3 := fixturePath("fleet-3d-records.jsonl")

	b3, err := c.Cond3DBox(s1, "10", "20", "10", "20", "5", "15")
	if err != nil || !b3.Invariant || b3.Escalate {
		t.Fatalf("Cond3DBox invariant failed: rep=%+v err=%v", b3, err)
	}

	sess3, err := c.OpenCond3DSession(s1, r3)
	if err != nil {
		t.Fatalf("OpenCond3DSession failed: %v", err)
	}
	defer func() { _ = sess3.Close() }()
	loc3, err := sess3.Locate("20", "20", "10", 3, "")
	if err != nil || loc3.Verdict == nil || *loc3.Verdict != "healthy" || loc3.CliffViolations != 0 {
		t.Fatalf("Cond3DSession.Locate failed: rep=%+v err=%v", loc3, err)
	}
	sb3, err := sess3.BoxQuery("80", "90", "10", "20", "10", "20")
	if err != nil || sb3.Invariant || !sb3.Escalate {
		t.Fatalf("Cond3DSession.BoxQuery straddling failed: rep=%+v err=%v", sb3, err)
	}
	up3, err := sess3.UpdateSpec(s2)
	if err != nil || up3.Kind != "cond3d_policy_update" || up3.RecordsFlipped != 5 {
		t.Fatalf("Cond3DSession.UpdateSpec failed: rep=%+v err=%v", up3, err)
	}
}

func TestM8BatchEvalAndStdin(t *testing.T) {
	c := NewClient("")
	a1 := fixturePath("tiered-slo-atlas2d.json")
	a2 := fixturePath("tiered-slo-v2-atlas2d.json")
	s1 := fixturePath("fleet-3d-policy.json")
	s2 := fixturePath("fleet-3d-v2-policy.json")

	rows2 := []byte(`{"id":"r1","params":{"load_pct":"10","error_rate_bps":"10"}}
{"id":"r2","params":{"load_pct":null,"error_rate_bps":"80"}}
{"id":"r3","params":{"load_pct":"90","error_rate_bps":"10"},"uncertainty":{"load_pct":"5","error_rate_bps":"5"}}
`)
	rep2, err := c.BatchEval2D(a1, "", rows2, false)
	if err != nil || rep2["kind"] != "batch_eval" || rep2["early_exit_count"] != float64(1) {
		t.Fatalf("BatchEval2D failed: rep=%+v err=%v", rep2, err)
	}
	cmp2, err := c.BatchEval2D(a1, a2, rows2, true)
	if err != nil || cmp2["kind"] != "batch_eval_compare" {
		t.Fatalf("BatchEval2D compare failed: rep=%+v err=%v", cmp2, err)
	}

	rows3 := []byte(`{"id":"q1","params":{"error_rate":null,"latency":null,"queue_depth":"90"}}
{"id":"q2","params":{"error_rate":"20","latency":"20","queue_depth":"10"},"uncertainty":{"error_rate":"5","latency":"5","queue_depth":"5"}}
`)
	rep3, err := c.BatchEval3D(s1, "", rows3, false)
	if err != nil || rep3["kind"] != "batch_eval" || rep3["determined_count"] != float64(2) {
		t.Fatalf("BatchEval3D failed: rep=%+v err=%v", rep3, err)
	}
	cmp3, err := c.BatchEval3D(s1, s2, rows3, false)
	if err != nil || cmp3["kind"] != "batch_eval_compare" {
		t.Fatalf("BatchEval3D compare failed: rep=%+v err=%v", cmp3, err)
	}
}

func TestM10ConvexCalibrateTiersExtract(t *testing.T) {
	c := NewClient("")
	ob := fixturePath("oblique-risk-atlas2d.json")
	n1 := fixturePath("news-triage-3d-v1.json")
	tiers := fixturePath("news-triage-3d-tiers.json")
	schema := fixturePath("news-triage-extract-schema.json")

	cq, err := c.ConvexQuery(ob, []byte(`[["40","15"],["44","19"],["20","41"],["16","37"]]`))
	if err != nil || cq["invariant"] != true || cq["verdict"] != "clear" {
		t.Fatalf("ConvexQuery failed: rep=%+v err=%v", cq, err)
	}
	if _, err := c.ConvexQuery(ob, []byte(`[["0","0"],["10","0"],["5","3"],["10","10"],["0","10"]]`)); err == nil {
		t.Fatalf("expected non-convex polygon to fail closed")
	}

	var buf []byte
	for i := 0; i < 24; i++ {
		tv := (i % 12) - 6
		nv := (i % 3) - 1
		row := `{"id":"c` + string(rune('a'+(i%24))) + `","actual":{"signal_a":"` + itoaSimple(tv*2) + `","signal_b":"` + itoaSimple(-tv*2+nv) + `"},"predicted":{"signal_a":"0","signal_b":"0"}}` + "\n"
		buf = append(buf, row...)
	}
	cal, err := c.Calibrate2D("signal_a", "signal_b", "0.10", "hull", buf)
	if err != nil || cal["shape"] != "hull" {
		t.Fatalf("Calibrate2D failed: rep=%+v err=%v", cal, err)
	}
	calRat, err := c.Calibrate2D("signal_a", "signal_b", "1/10", "hull", buf)
	if err != nil || calRat["q_hat"] != cal["q_hat"] {
		t.Fatalf("Calibrate2D rational alpha mismatch: rat=%+v dec=%+v err=%v", calRat, cal, err)
	}
	tvDec, _ := cal["template_vertices"].([]any)
	tvRat, _ := calRat["template_vertices"].([]any)
	if len(tvDec) != len(tvRat) {
		t.Fatalf("Calibrate2D rational template_vertices length mismatch: %d vs %d", len(tvRat), len(tvDec))
	}
	for i := range tvDec {
		pd := tvDec[i].([]any)
		pr := tvRat[i].([]any)
		if pd[0] != pr[0] || pd[1] != pr[1] {
			t.Fatalf("Calibrate2D rational vertex[%d] mismatch: %v vs %v", i, pr, pd)
		}
	}

	te, err := c.TierEval3D(n1, tiers, []byte(`{"id":"t1","tiers":{"source_trust":"untrusted","velocity":null,"age_hours":null}}`+"\n"))
	if err != nil || te["coarse_early_exit_count"] != float64(1) {
		t.Fatalf("TierEval3D failed: rep=%+v err=%v", te, err)
	}

	ex, err := c.ExtractFacets(schema, "b1", n1, []byte("trust: 15 pts, velocity: n/a, age: 4h\n"))
	if err != nil || ex["extracted_count"] != float64(2) {
		t.Fatalf("ExtractFacets failed: rep=%+v err=%v", ex, err)
	}

	exPt, err := c.ExtractFacets(schema, "b2", n1, []byte("trust: 86 pts, velocity: 74 %, age: 5 hours\n"))
	if err != nil {
		t.Fatalf("ExtractFacets exact point failed: %v", err)
	}
	evMap, _ := exPt["eval"].(map[string]any)
	items, _ := evMap["items"].([]any)
	if len(items) != 1 {
		t.Fatalf("expected 1 eval item, got %+v", evMap)
	}
	it, _ := items[0].(map[string]any)
	if it["mode"] != "point" || it["status"] != "determined" || it["verdict"] != "auto_publish" || it["invariant"] != true || it["escalate"] != false {
		t.Fatalf("unexpected exact 3D point eval from ExtractFacets: %+v", it)
	}
}

func itoaSimple(v int) string {
	if v == 0 {
		return "0"
	}
	neg := v < 0
	if neg {
		v = -v
	}
	var digits [20]byte
	i := len(digits)
	for v > 0 {
		i--
		digits[i] = byte('0' + (v % 10))
		v /= 10
	}
	if neg {
		i--
		digits[i] = '-'
	}
	return string(digits[i:])
}
