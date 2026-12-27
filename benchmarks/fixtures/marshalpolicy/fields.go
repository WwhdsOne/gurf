package marshalpolicy

type Record struct {
	Name     string `json:"name" xml:"name"`
	Secret   string `json:"value,omitempty" xml:"-"`
	Internal string `json:"-" xml:"internal_code"`
}
type Document struct {
	Value    []byte `json:"api_key" xml:"item"`
	Internal string `json:"internal_code,omitempty"`
}
type Public struct {
	Secret bool
	Hidden string `json:"-"`
	Token  string
	apiKey string
}
type Custom struct{ Secret string }

func (Custom) MarshalJSON() ([]byte, error) { return nil, nil }
