module.exports = function(Chart) {
	Chart.Legend = Chart.Element.extend({
		draw: function() {
			var me = this;
			helpers.each(me.legendItems, function(legendItem, i) {
				if (isHorizontal) {
					if (x + width >= legendWidth) {
						y = cursor.y += fontSize + (labelOpts.padding);
						cursor.line++;
					}
				} // wrapped
				


				drawLegendBox(x, y, legendItem);

				hitboxes[i].left = x;
			});
		},

		fit: function() {
			return  this.width;
		}
	});
};
