package checks

import (
	"errors"
	"io"
	"net/http"
	"strings"

	"example.org/genericfunc/flow"
)

func Validate(id uint64) error {
	if id == 0 {
		return errors.New("missing id")
	}
	return nil
}

func Size(id uint64) uint { return uint(id % 100) }

func Measure(id uint64) (uint, error) { return Size(id), Validate(id) }

func Fetch(id uint64) *http.Response {
	return &http.Response{StatusCode: 200, Body: io.NopCloser(strings.NewReader("ok"))}
}

type Check = flow.Task[error]
type Group = map[string][]flow.Stage[uint64, error]
type Queue = map[string][]flow.Task[error]
