package catalog

type Page[T any] = []*Reader[T]
type Volume[T any] = map[string]Page[T]
type Archive[T any] = *Reader[Volume[T]]

func Preview[T any](data *Reader[map[string][]*Reader[T]]) T {
	return data.Load()["latest"][0].Load()
}

type Latest[T any] = Reader[Volume[T]]
type Invalid[T any] struct {
	Fault
	Backup *Latest[T]
}
type Rejected[T any] = Invalid[Page[T]]
type Legacy = Rejected[int]

func Rejection() *Legacy { return nil }
