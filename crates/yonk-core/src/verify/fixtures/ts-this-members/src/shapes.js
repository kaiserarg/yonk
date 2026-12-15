export class Shape {
  describe() {
    return this.name() + this.area();
  }

  area() {
    return 0;
  }

  name() {
    return 'shape';
  }

  // `this` in a plain function is not the shape: any `area`.
  each(list) {
    return list.map(function () {
      return this.area();
    });
  }
}

export class Square extends Shape {
  area() {
    return 4;
  }

  // Inherited from `Shape`.
  label() {
    return this.name();
  }
}

export class Circle extends Shape {
  area() {
    return 3;
  }
}

export class Other {
  area() {
    return 9;
  }
}
