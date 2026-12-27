package adapter

import (
	"net/http"

	"example.org/crossgeneric/store"
)

type Failure = error
type Fault = Failure
type LastError = store.Cell[error]

type Job struct{ LastError }
type Queue struct{ *Job }
type Jobs = Queue

type Stream[T any] struct{ store.Reader[T] }
type Replies = Stream[*http.Response]

type Quantity = uint
type Units = Quantity
type Serial uint

// The direct method hides the promoted method with the same name.
type Healthy struct{ Job }

func (Healthy) Read() bool { return true }
