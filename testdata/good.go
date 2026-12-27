package example

type Names []string

// Name string `validate:"dive"`
const example = "validate:\"dive\""

type Request struct {
	Names   Names                  `validate:"dive,custom"`
	Roles   *[][]string            `binding:"omitempty,dive,dive,required"`
	Labels  map[[2]string][]string `validate:"dive,keys,dive,required,endkeys,dive"`
	Name    string                 `json:"name" validate:"required_if=Role 'team lead'"`
	Role    string                 `validate:"oneof=keys endkeys,ne=dive"`
	Ignored string                 `validate:"-"`
	hidden  string                 `validate:"dive"`
}
