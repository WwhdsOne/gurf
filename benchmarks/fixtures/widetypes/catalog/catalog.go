package catalog

// Regions and channels specialize a shared block of counter types.
type Tag[K, V any] struct{ Value V }
type Region[T any] struct {
	North[T]
	South[T]
	East[T]
	West[T]
	Local[T]
	Remote[T]
	Backup[T]
	Primary[T]
}

type North[T any] = Channel[Tag[int8, T]]
type South[T any] = Channel[Tag[int16, T]]
type East[T any] = Channel[Tag[int32, T]]
type West[T any] = Channel[Tag[int64, T]]
type Local[T any] = Channel[Tag[uint8, T]]
type Remote[T any] = Channel[Tag[uint16, T]]
type Backup[T any] = Channel[Tag[uint32, T]]
type Primary[T any] = Channel[Tag[uint64, T]]

type Channel[T any] struct {
	Events[T]
	Bytes[T]
	Drops[T]
	Retries[T]
	Reads[T]
	Writes[T]
	Opens[T]
	Closes[T]
}

type Events[T any] = Counters[Tag[int8, T]]
type Bytes[T any] = Counters[Tag[int16, T]]
type Drops[T any] = Counters[Tag[int32, T]]
type Retries[T any] = Counters[Tag[int64, T]]
type Reads[T any] = Counters[Tag[uint8, T]]
type Writes[T any] = Counters[Tag[uint16, T]]
type Opens[T any] = Counters[Tag[uint32, T]]
type Closes[T any] = Counters[Tag[uint64, T]]

type Counters[T any] struct {
	int8
	int16
	int32
	int64
	uint8
	uint16
	uint32
	uint64
}

type Reader[T any] struct{ Value T }

func (r Reader[T]) Load() T { return r.Value }

type Current[T any] struct{ Reader[T] }
type Version[T any] struct{ Current[T] }
type History[T any] struct{ Version[T] }
type Report[T any] struct {
	Region[T]
	History[T]
}

type Fault struct{ error }
type Detail struct{ Fault }
type Status struct{ Detail }
type Failure struct {
	Region[int]
	Status
}

func Problem() Failure { return Failure{} }

type Left struct{ Fault }
type Right struct{ Fault }
type Conflict struct {
	Left
	Right
}

// Neither path wins, so Conflict does not implement error.
func Ambiguous() Conflict { return Conflict{} }
