package main

import (
	"encoding/json"
	"io"
)

// logFields are the only parts of a library log line that are kept. The libraries also attach raw
// server data and errors, which can hold names, messages or signed links.
var logFields = []string{"level", "component", "reference_name", "dependency", "message"}

// quietLog passes library log lines on without the data attached to them.
type quietLog struct{ out io.Writer }

func (q quietLog) Write(line []byte) (int, error) {
	var all map[string]any
	if json.Unmarshal(line, &all) != nil {
		return len(line), nil
	}
	kept := map[string]any{}
	for _, name := range logFields {
		if text, ok := all[name].(string); ok {
			kept[name] = text
		}
	}
	text, err := json.Marshal(kept)
	if err != nil {
		return 0, err
	}
	if _, err := q.out.Write(append(text, '\n')); err != nil {
		return 0, err
	}
	return len(line), nil
}
