package main

import (
	"bytes"
	"errors"
	"strings"
	"testing"

	"github.com/rs/zerolog"
)

func TestLibraryLogsLoseTheirData(t *testing.T) {
	var out bytes.Buffer
	log := zerolog.New(quietLog{&out})
	log.Warn().Str("reference_name", "upsertThing").Any("data", []any{19, "Secret Name"}).
		Err(errors.New("https://host/?token=secret")).Msg("Unknown procedure")
	want := `{"level":"warn","message":"Unknown procedure","reference_name":"upsertThing"}`
	if got := strings.TrimSpace(out.String()); got != want {
		t.Fatalf("got %s, want %s", got, want)
	}
}
