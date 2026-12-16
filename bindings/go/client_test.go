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
