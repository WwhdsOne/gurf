package store

type Journal struct{}

func Open() error            { return nil }
func (Journal) Flush() error { return nil }
func (Journal) Commit() int  { return 0 }
