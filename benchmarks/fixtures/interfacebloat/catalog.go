package catalog

type Reader interface {
	Lookup(id string) (string, bool)
	List() []string
}

type Catalog interface {
	Reader
	Store(
		id string,
		name string,
	) error
	Drop(id string) error
}

func Retire(c interface {
	Open() error
	Close() error
	Reset() error
}) error {
	return c.Close()
}

type Number interface {
	~int | ~int32 | ~int64
	String() string
}
