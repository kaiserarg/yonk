module.exports = Chart.DatasetController.extend({
  update: function(reset) {
    this.updateElements(reset);
  },

  setHoverStyle: function(arc) {
    var model = arc._model;
    model.backgroundColor = helpers.color(model.backgroundColor).darken(0.1).rgbString();
  },

  removeHoverStyle: function(arc) {
    Chart.DatasetController.prototype.removeHoverStyle.call(this, arc);
  }
});
